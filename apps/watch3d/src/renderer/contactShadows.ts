import { InstancedMesh, Matrix4, MeshBasicMaterial, PlaneGeometry, type Texture, type Vector3 } from 'three';
import type { SandboxPlayer } from '../types/sandbox';
import type { Operator } from './Operator';

// replay_store/wire.rs::MAX_PLAYERS. Each standing player has two soles
// and a soft body projection, all in a single transparent draw.
const MAX_PLAYERS = 64;

export class ContactShadows extends InstancedMesh {
  private readonly pose = new Matrix4();

  constructor(map: Texture) {
    super(new PlaneGeometry(1, 1).rotateX(-Math.PI / 2), new MeshBasicMaterial({
      color: 0x000000, map, transparent: true, depthWrite: false, opacity: 0.58,
      polygonOffset: true, polygonOffsetFactor: -1, polygonOffsetUnits: -1,
    }), MAX_PLAYERS * 3);
    this.count = 0;
    // A cached instance bounding sphere would be stale after a seek.
    this.frustumCulled = false;
  }

  private ellipse(x: number, y: number, z: number, dx: number, dz: number, length: number, width: number) {
    this.pose.set(
      dx * length, 0, -dz * width, x,
      0, 1, 0, y,
      dz * length, 0, dx * width, z,
      0, 0, 0, 1,
    );
    this.setMatrixAt(this.count++, this.pose);
  }

  sync(players: readonly SandboxPlayer[], actors: readonly Operator[], scale: number, sun: Vector3) {
    this.count = 0;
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
    this.visible = this.count > 0;
    if (this.visible) this.instanceMatrix.needsUpdate = true;
  }
}
