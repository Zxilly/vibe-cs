import {
  BoxGeometry, CapsuleGeometry, ConeGeometry, DoubleSide, Group, MathUtils, Mesh,
  MeshBasicMaterial, MeshStandardMaterial, RingGeometry, SphereGeometry, Vector3,
} from 'three';
import { CSS2DObject } from 'three/addons/renderers/CSS2DRenderer.js';
import type { SandboxPlayer } from '../types/sandbox';
import type { MapTransform } from './coords';

export const TEAM = { CT: '#3b82f6', T: '#f59e0b' };

export function ring(inner: number, outer: number) {
  const mesh = new Mesh(new RingGeometry(inner, outer, 64),
    new MeshBasicMaterial({ side: DoubleSide, transparent: true, depthWrite: false }));
  mesh.rotation.x = -Math.PI / 2;
  mesh.position.y = 3;
  return mesh;
}

class Tag extends CSS2DObject {
  static readonly height = 31;
  private readonly stem = document.createElement('i');
  private readonly title = document.createElement('div');
  private readonly hp = document.createElement('div');
  private readonly badge = document.createElement('span');

  constructor() {
    super(document.createElement('div'));
    this.element.style.cssText += `;width:132px;box-sizing:border-box;padding:4px 7px;
      color:#f8fafc;background:rgba(5,13,21,.82);border:1px solid #ffffff30;
      border-left:3px solid var(--team);border-radius:5px;backdrop-filter:blur(8px);
      font:600 11px/15px system-ui,sans-serif;white-space:nowrap;pointer-events:none`;
    this.title.style.cssText = 'overflow:hidden;text-overflow:ellipsis';
    this.badge.style.cssText = 'float:right;color:#7fffe3;font-size:10px;margin-left:4px';
    const track = document.createElement('div');
    track.style.cssText = 'background:#ffffff26;height:3px;margin-top:3px';
    this.hp.style.cssText = 'background:var(--team);height:100%;transform-origin:left';
    track.append(this.hp);
    this.stem.style.cssText = 'position:absolute;left:50%;transform-origin:top left;height:1px;background:var(--team);opacity:.72';
    this.element.append(this.stem, this.badge, this.title, track);
    this.center.set(0.5, 1.2);
  }

  place(width: number, dx: number, dy: number) {
    this.element.style.width = `${width}px`;
    this.center.set(0.5 + dx / width, 0.5 + dy / Tag.height);
    const offset = Math.sign(dy) * Tag.height / 2;
    this.stem.style.top = `calc(50% + ${offset}px)`;
    this.stem.style.width = `${Math.hypot(dx, dy - offset)}px`;
    this.stem.style.transform = `rotate(${Math.atan2(dy - offset, dx)}rad)`;
  }

  sync(player: SandboxPlayer) {
    const weapon = player.activeWeapon.replace(/^weapon_/i, '').toUpperCase();
    const text = `${player.team}-${player.slot}: ${player.name}${weapon ? ` \u00b7 ${weapon}` : ''}`;
    const badge = player.isPlanting ? 'PLANT' : player.isDefusing ? 'DEFUSE' : player.hasBomb ? 'C4' : '';
    if (this.title.textContent !== text) this.title.textContent = text;
    if (this.badge.textContent !== badge) this.badge.textContent = badge;
    this.element.style.setProperty('--team', TEAM[player.team]);
    this.hp.style.transform = `scaleX(${MathUtils.clamp(player.health / 100, 0, 1)})`;
  }
}

export class Operator extends Group {
  readonly tag = new Tag();
  private readonly suit = new MeshStandardMaterial({ roughness: 0.55, emissiveIntensity: 0.42 });
  private readonly accent = new MeshBasicMaterial();
  private readonly standing = new Group();
  private readonly fallen = new Group();
  private readonly pulse = ring(43, 50);
  private readonly base = ring(28, 35);
  private readonly vision = new Mesh(new ConeGeometry(1, 1, 24, 1, true)
    .translate(0, -0.5, 0).rotateZ(Math.PI / 2), new MeshBasicMaterial({
      transparent: true, depthWrite: false, side: DoubleSide,
    }));
  private readonly last = new Vector3();

  constructor() {
    super();
    const torso = new Mesh(new CapsuleGeometry(15, 19, 4, 10), this.suit);
    torso.position.y = 31;
    const head = new Mesh(new SphereGeometry(13, 12, 8), this.suit);
    head.position.y = 59;
    const visor = new Mesh(new BoxGeometry(8, 8, 22), this.accent);
    visor.position.set(10, 60, 0);
    const pointer = new Mesh(new ConeGeometry(11, 19, 3), this.accent);
    pointer.rotation.z = -Math.PI / 2;
    pointer.position.set(40, 5, 0);
    this.standing.add(torso, head, visor, pointer);
    const cross = new Mesh(new BoxGeometry(56, 7, 10), new MeshBasicMaterial({ color: 0x9caab8 }));
    cross.position.y = 5;
    cross.rotation.y = Math.PI / 4;
    const other = cross.clone();
    other.rotation.y *= -1;
    this.fallen.add(cross, other);
    this.add(this.standing, this.fallen, this.base, this.pulse, this.vision, this.tag);
  }

  updatePlayer(player: SandboxPlayer, previous: SandboxPlayer | undefined, t: number,
    transform: MapTransform, time: number, labels: boolean, sightlines: boolean) {
    const { alive, isDucking, isPlanting, isDefusing, hasBomb } = player;
    const from = previous?.alive === alive ? previous : player;
    transform.source2ToSandbox(from.position, this.last);
    transform.source2ToSandbox(player.position, this.position).lerp(this.last, 1 - t);
    this.scale.setScalar(transform.scale);
    const yawDelta = MathUtils.euclideanModulo(player.yaw - from.yaw + 180, 360) - 180;
    this.rotation.y = MathUtils.degToRad(from.yaw + yawDelta * t);
    const duck = MathUtils.lerp(Number(from.isDucking), Number(isDucking), t);
    this.standing.scale.y = 1 - 0.25 * duck;
    this.standing.visible = this.base.visible = alive;
    this.fallen.visible = !alive;
    const color = TEAM[player.team];
    this.suit.color.set(color);
    this.suit.emissive.set(color);
    this.accent.color.set(player.isShooting ? 0xffea91 : 0xe5fbff).multiplyScalar(2);
    this.base.material.color.set(color).multiplyScalar(2.2);
    this.pulse.visible = alive && (isPlanting || isDefusing || hasBomb);
    this.pulse.material.color.set(isDefusing ? 0x55ffcf : isPlanting ? 0xff4638 : 0xffbc45).multiplyScalar(2);
    const phase = time * (isPlanting || isDefusing ? 2.4 : 1.2) % 1;
    this.pulse.scale.setScalar(1 + phase * 0.65);
    this.pulse.material.opacity = 1 - phase;

    this.vision.visible = alive && sightlines;
    const scoped = player.isScoped || /^(weapon_)?awp$/i.test(player.activeWeapon);
    this.vision.position.y = 64 - 18 * duck;
    // Local +X is forward. Positive Source pitch looks down before yaw about +Y.
    this.vision.rotation.z = -MathUtils.degToRad(MathUtils.lerp(from.pitch, player.pitch, t));
    this.vision.scale.set(scoped ? 1500 : 520, scoped ? 14 : 40, scoped ? 32 : 245);
    this.vision.material.color.set(scoped ? 0x2cdfff : color).multiplyScalar(scoped ? 2.5 : 1.2);
    this.vision.material.opacity = scoped ? 0.36 : 0.105;
    this.tag.visible = alive && labels;
    this.tag.position.y = 83 - 18 * duck;
    if (this.tag.visible) this.tag.sync(player);
  }
}
