import {
  BufferAttribute, BufferGeometry, Mesh, MeshBasicMaterial, StreamDrawUsage, type Texture, type Vector3,
} from 'three';
import type { SandboxPlayer } from '../types/sandbox';
import type { Operator } from './Operator';

// replay_store/wire.rs::MAX_PLAYERS. Each standing player has two soles
// and a soft body projection, all in a single transparent draw.
const MAX_PLAYERS = 64;
const QUADS = MAX_PLAYERS * 3;

export class ContactShadows extends Mesh<BufferGeometry, MeshBasicMaterial> {
  // Three uploads DynamicDrawUsage even without a version change. Stream
  // positions only on demand, with ranges expressed in float components.
  private readonly vertices = new BufferAttribute(new Float32Array(QUADS * 12), 3).setUsage(StreamDrawUsage);
  private cursor = 0;
  private previousEnd = 0;

  constructor(map: Texture) {
    super(new BufferGeometry(), new MeshBasicMaterial({
      color: 0x000000, map, transparent: true, depthWrite: false, opacity: 0.58,
      polygonOffset: true, polygonOffsetFactor: -1, polygonOffsetUnits: -1,
    }));
    const uv = new Float32Array(QUADS * 8);
    const indices = new Uint16Array(QUADS * 6);
    for (let i = 0; i < QUADS; i++) {
      const v = i * 4;
      uv.set([0, 1, 1, 1, 0, 0, 1, 0], i * 8);
      indices.set([v, v + 2, v + 1, v + 2, v + 3, v + 1], i * 6);
    }
    this.geometry.setAttribute('position', this.vertices);
    this.geometry.setAttribute('uv', new BufferAttribute(uv, 2));
    this.geometry.setIndex(new BufferAttribute(indices, 1));
    this.geometry.setDrawRange(0, 0);
    this.visible = false;
    // A cached bounding sphere would be stale after a seek.
    this.frustumCulled = false;
  }

  private corner(x: number, y: number, z: number) {
    const { array, updateRanges } = this.vertices;
    const start = this.cursor;
    this.cursor += 3;
    x = Math.fround(x);
    y = Math.fround(y);
    z = Math.fround(z);
    if (start < this.previousEnd && array[start] === x && array[start + 1] === y && array[start + 2] === z) return;
    array[start] = x;
    array[start + 1] = y;
    array[start + 2] = z;
    const last = updateRanges[updateRanges.length - 1];
    if (last && last.start + last.count === start) last.count += 3;
    else this.vertices.addUpdateRange(start, 3);
  }

  private ellipse(x: number, y: number, z: number, dx: number, dz: number, length: number, width: number) {
    const ax = dx * length / 2, az = dz * length / 2;
    const bx = -dz * width / 2, bz = dx * width / 2;
    this.corner(x - ax - bx, y, z - az - bz);
    this.corner(x + ax - bx, y, z + az - bz);
    this.corner(x - ax + bx, y, z - az + bz);
    this.corner(x + ax + bx, y, z + az + bz);
  }

  sync(players: readonly SandboxPlayer[], actors: readonly Operator[], scale: number, sun: Vector3) {
    this.vertices.clearUpdateRanges();
    this.previousEnd = this.cursor;
    this.cursor = 0;
    const horizontal = Math.hypot(sun.x, sun.z);
    const sx = horizontal ? -sun.x / horizontal : 1;
    const sz = horizontal ? -sun.z / horizontal : 0;
    const slope = Math.min(1, horizontal / Math.max(sun.y, 0.001));
    for (let i = 0; i < Math.min(players.length, MAX_PLAYERS); i++) {
      const player = players[i];
      const actor = actors[i];
      const { x, z } = actor.position;
      const y = actor.position.y + 0.4 * scale;
      const dx = Math.cos(actor.rotation.y), dz = -Math.sin(actor.rotation.y);
      if (!player.alive) {
        this.ellipse(x, y, z, dx, dz, 94 * scale, 34 * scale);
        continue;
      }

      // Only project the lower body. Long shadows on a horizontal plane
      // would float beyond steps and ledges.
      const reach = slope * (player.isDucking ? 14 : 24) * scale;
      this.ellipse(x + sx * reach / 2, y, z + sz * reach / 2, sx, sz, 40 * scale + reach, 34 * scale);
      // CT/T model sole centres measured in local X/Z, in Source units.
      // The primitive fallback stands with its feet much closer together.
      const front = actor.usesModel ? 14.5 : 4, side = actor.usesModel ? -9.5 : 5;
      const rear = actor.usesModel ? -11.5 : -4, heel = actor.usesModel ? 6.5 : -5;
      this.ellipse(x + (dx * front - dz * side) * scale, y, z + (dz * front + dx * side) * scale,
        dx, dz, 24 * scale, 16 * scale);
      this.ellipse(x + (dx * rear - dz * heel) * scale, y, z + (dz * rear + dx * heel) * scale,
        dx, dz, 22 * scale, 19 * scale);
    }
    this.geometry.setDrawRange(0, this.cursor / 12 * 6);
    this.visible = this.cursor > 0;
    if (this.vertices.updateRanges.length) this.vertices.needsUpdate = true;
  }
}
