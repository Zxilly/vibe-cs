import {
  Box3, DataTexture, DynamicDrawUsage, Group, InstancedBufferAttribute, InstancedMesh, LinearFilter,
  LinearMipmapLinearFilter, Matrix4, PlaneGeometry, Ray, ShaderMaterial, Vector3, type Plane,
} from 'three';

import type { MapBatch, MapScene } from '../../data/mapSceneBinary';
import type { ReplayBulletTrace, ReplayFrameRecord, ReplayPlayerRecord } from '../../shared/desktop/dto';
import { frameIndexAtTick, type ReplaySlice } from '../map/replayModel';
import { mapBatchBounds } from './mapBatchBounds';
import type { Point3 } from './sceneMath';
import { clamp01, generator, seedOf, smoothstep, TAU } from './utilityParticles';

export interface WorldSurfaceContact {
  readonly position: Point3;
  /** Source-space normal facing the exposed side of the receiver. */
  readonly normal: Point3;
  readonly material?: 'concrete' | 'wood' | 'metal';
}

export interface WorldSurfaceQuery {
  /** Walkable face at the supplied XY, allowing a small probe above the position for quantization. */
  ground(position: Point3, maxDrop: number): WorldSurfaceContact | null;
  /** Nearest exposed solid surface along the finite Source-space segment. */
  trace(from: Point3, to: Point3): WorldSurfaceContact | null;
}

/** Match the recorded endpoint within the quantization tolerance of a receiver. */
export function bulletSurfaceContact(trace: ReplayBulletTrace, surface: WorldSurfaceQuery): WorldSurfaceContact | null {
  const [x, y, z] = trace.end;
  const dx = x - trace.start[0], dy = y - trace.start[1], dz = z - trace.start[2];
  const length = Math.hypot(dx, dy, dz);
  if (length === 0) return null;
  const before = Math.min(4, length) / length, after = 2 / length;
  return surface.trace([x - before * dx, y - before * dy, z - before * dz],
    [x + after * dx, y + after * dy, z + after * dz]);
}

interface ReceiverSection {
  readonly bounds: Box3;
  readonly centre: Vector3;
  readonly batch: MapBatch;
  readonly start: number;
  readonly end: number;
}

interface ReceiverNode {
  readonly bounds: Box3;
  readonly sections?: readonly ReceiverSection[];
  readonly children?: readonly ReceiverNode[];
}

const GROUND_PROBE_LIFT = 3;
const SURFACE_EPSILON = 0.005;

function receiverNode(sections: ReceiverSection[]): ReceiverNode {
  const bounds = new Box3();
  for (const section of sections) bounds.union(section.bounds);
  if (sections.length <= 6) return { bounds, sections };
  const centres = new Box3().setFromPoints(sections.map((section) => section.centre));
  const size = centres.getSize(new Vector3());
  const axis = size.x >= size.y && size.x >= size.z ? 'x' : size.y >= size.z ? 'y' : 'z';
  sections.sort((a, b) => a.centre[axis] - b.centre[axis]);
  const half = sections.length >>> 1;
  return { bounds, children: [receiverNode(sections.slice(0, half)), receiverNode(sections.slice(half))] };
}

/** Static, camera-independent receiver queries over the map's quantized opaque draw ranges.
 * The map artifact has geometry and shading parameters but no concrete/wood/metal surface tags. */
export class MapDecalSurface implements WorldSurfaceQuery {
  private readonly root: ReceiverNode;
  private readonly ray = new Ray();
  private readonly hit = new Vector3();
  private readonly normal = new Vector3();
  private readonly a = new Vector3();
  private readonly b = new Vector3();
  private readonly c = new Vector3();
  private readonly edge = new Vector3();
  private readonly nearestPoint = new Vector3();
  private readonly nearestNormal = new Vector3();
  private nearest = Infinity;

  constructor(private readonly map: MapScene) {
    const sections: ReceiverSection[] = [];
    const { origin, step } = map;
    const add = (batch: MapBatch, start: number, end: number, min: Point3, max: Point3) => {
      const bounds = new Box3(
        new Vector3(origin[0] + min[0] * step[0], origin[1] + min[1] * step[1], origin[2] + min[2] * step[2]),
        new Vector3(origin[0] + max[0] * step[0], origin[1] + max[1] * step[1], origin[2] + max[2] * step[2]),
      ).expandByScalar(SURFACE_EPSILON);
      sections.push({ bounds, centre: bounds.getCenter(new Vector3()), batch, start, end });
    };
    for (const batch of map.batches) {
      const material = map.materials[batch.material]!;
      if (batch.overlay || material.alpha !== 'opaque' || material.water !== null || batch.indices.length === 0) continue;
      if (batch.sections.length === 0) {
        const { min, max } = mapBatchBounds(batch.positions);
        add(batch, 0, batch.indices.length, [min.x, min.y, min.z], [max.x, max.y, max.z]);
      } else {
        let start = 0;
        for (const range of batch.sections) {
          const end = start + range.indexCount;
          if (end > start) add(batch, start, end, range.min, range.max);
          start = end;
        }
      }
    }
    this.root = receiverNode(sections);
  }

  ground(position: Point3, maxDrop: number): WorldSurfaceContact | null {
    this.ray.origin.set(position[0], position[1], position[2] + GROUND_PROBE_LIFT);
    this.ray.direction.set(0, 0, -1);
    return this.cast(maxDrop + GROUND_PROBE_LIFT, true);
  }

  trace(from: Point3, to: Point3): WorldSurfaceContact | null {
    this.ray.origin.set(from[0], from[1], from[2]);
    this.ray.direction.set(to[0] - from[0], to[1] - from[1], to[2] - from[2]);
    const length = this.ray.direction.length();
    if (length === 0) return null;
    this.ray.direction.divideScalar(length);
    return this.cast(length, false);
  }

  private cast(length: number, ground: boolean): WorldSurfaceContact | null {
    this.nearest = length + SURFACE_EPSILON;
    this.visit(this.root, ground);
    if (this.nearest > length) return null;
    const p = this.nearestPoint, n = this.nearestNormal;
    return { position: [p.x, p.y, p.z], normal: [n.x, n.y, n.z] };
  }

  private overlaps(bounds: Box3): boolean {
    if (bounds.containsPoint(this.ray.origin)) return true;
    return this.ray.intersectBox(bounds, this.hit) !== null
      && this.hit.distanceToSquared(this.ray.origin) <= this.nearest ** 2;
  }

  private visit(node: ReceiverNode, ground: boolean): void {
    if (!this.overlaps(node.bounds)) return;
    if (node.children !== undefined) {
      for (const child of node.children) this.visit(child, ground);
      return;
    }
    for (const { batch, bounds, start, end } of node.sections!) {
      if (!this.overlaps(bounds)) continue;
      const backfaceCulling = ground || !this.map.materials[batch.material]!.twoSided;
      for (let i = start; i < end; i += 3) {
        this.vertex(this.a, batch.positions, batch.indices[i]!);
        this.vertex(this.b, batch.positions, batch.indices[i + 1]!);
        this.vertex(this.c, batch.positions, batch.indices[i + 2]!);
        if (this.ray.intersectTriangle(this.a, this.b, this.c, backfaceCulling, this.hit) === null) continue;
        const distance = this.hit.distanceTo(this.ray.origin);
        if (distance >= this.nearest) continue;
        this.normal.subVectors(this.b, this.a).cross(this.edge.subVectors(this.c, this.a)).normalize();
        if (ground && this.normal.z < 0.65) continue;
        if (this.normal.dot(this.ray.direction) > 0) this.normal.negate();
        this.nearest = distance;
        this.nearestPoint.copy(this.hit);
        this.nearestNormal.copy(this.normal);
      }
    }
  }

  private vertex(target: Vector3, grid: Uint16Array, vertex: number): void {
    const { origin, step } = this.map;
    const i = vertex * 3;
    target.set(origin[0] + grid[i]! * step[0], origin[1] + grid[i + 1]! * step[1], origin[2] + grid[i + 2]! * step[2]);
  }
}

const HE_MAX_FLOOR_DROP = 36;
const INFERNO_MAX_FLOOR_DROP = 20;
const INFERNO_FADE_SECONDS = 34;
const INFERNO_CELL = 15;
const BULLET_CAPACITY = 256;
const BLOOD_CAPACITY = 128;
const SCORCH_CAPACITY = 64;
const BURN_CAPACITY = 384;
const TILE_SIZE = 64;
const ATLAS_COLUMNS = 4;
const ATLAS_ROWS = 2;
const SCORCH = 0, BURN = 1, CONCRETE = 2, WOOD = 3, METAL = 4, BLOOD = 5;
const BULLET_MATERIALS = { concrete: CONCRETE, wood: WOOD, metal: METAL } as const;
const NORMAL_OFFSET = 0.14;

function decalAtlas(): DataTexture {
  const width = TILE_SIZE * ATLAS_COLUMNS;
  const height = TILE_SIZE * ATLAS_ROWS;
  const data = new Uint8Array(width * height * 4);
  const random = generator(0.7532);
  const droplets = Array.from({ length: 24 }, () => {
    const x = random() * 1.35 - 0.55;
    return { x, y: (random() - 0.5) * (0.22 + 0.8 * (x + 0.55)), r: 0.021 + random() ** 2 * 0.11 };
  });
  for (let tile = SCORCH; tile <= BLOOD; tile += 1) {
    const offsetX = (tile % ATLAS_COLUMNS) * TILE_SIZE;
    const offsetY = Math.floor(tile / ATLAS_COLUMNS) * TILE_SIZE;
    for (let j = 0; j < TILE_SIZE; j += 1) {
      for (let i = 0; i < TILE_SIZE; i += 1) {
        const x = (2 * (i + 0.5)) / TILE_SIZE - 1, y = (2 * (j + 0.5)) / TILE_SIZE - 1;
        const grain = random();
        const grit = Math.sin(37 * x + 23 * y) * Math.sin(31 * y - 24 * x);
        const distance = Math.hypot(x, y);
        const angle = Math.atan2(y, x);
        const ragged = distance * (1 + 0.10 * Math.sin(angle * 7) + 0.06 * Math.sin(angle * 13) + 0.08 * grit);
        let mask: number;
        let chip = grain * 0.15;
        if (tile === SCORCH) {
          const soot = 1 - smoothstep(0.22, 0.88, ragged);
          mask = soot * (0.64 + 0.27 * grain + 0.09 * Math.cos(angle * 19)) + 0.20 * Math.exp(-11 * distance ** 2);
        } else if (tile === BURN) {
          const heat = Math.sin(x * 10.2 + y * 4.8) * Math.sin(y * 11.1 - 2 * x);
          mask = (1 - smoothstep(0.20, 0.88, ragged)) * (0.70 + 0.24 * heat + 0.19 * grain);
        } else if (tile === BLOOD) {
          const width = 0.37 + 0.15 * smoothstep(-0.6, 0.35, x);
          const pool = Math.hypot((x + 0.17) / 0.46, y / width) * (1 + 0.15 * grit);
          mask = (1 - smoothstep(0.67, 1, pool)) * (0.8 + 0.2 * grain);
          for (const drop of droplets) {
            const d = Math.hypot((x - drop.x) * 0.72, y - drop.y) / drop.r;
            mask = Math.max(mask, (1 - smoothstep(0.56, 1, d)) * 0.76);
          }
        } else {
          const long = tile === WOOD ? 0.82 : 1.22;
          const core = Math.hypot(x * long, y * 1.35) * (1 + 0.13 * grit);
          const rays = Math.max(0, Math.cos(angle * (tile === WOOD ? 2 : 7) + 0.5 * distance)) ** 9;
          mask = Math.max(1 - smoothstep(0.29, 0.47, core), rays * (1 - smoothstep(0.05, 0.70, distance)) * 0.55);
          chip = (0.7 + 0.3 * grain) * smoothstep(0.26, 0.42, core);
        }
        const index = 4 * ((offsetY + j) * width + offsetX + i);
        data[index] = Math.round(clamp01(mask * (1 - smoothstep(0.83, 0.96, Math.max(Math.abs(x), Math.abs(y))))) * 255);
        data[index + 1] = Math.round(chip * 255);
        data[index + 3] = 255;
      }
    }
  }
  const atlas = new DataTexture(data, width, height);
  atlas.minFilter = LinearMipmapLinearFilter;
  atlas.magFilter = LinearFilter;
  atlas.generateMipmaps = true;
  atlas.needsUpdate = true;
  return atlas;
}

const DECAL_VERTEX = /* glsl */ `
  attribute vec2 decalStyle;
  varying vec2 decalUv;
  varying vec2 style;
  #include <clipping_planes_pars_vertex>
  void main() {
    decalUv = uv;
    style = decalStyle;
    vec4 mvPosition = modelViewMatrix * instanceMatrix * vec4(position, 1.0);
    gl_Position = projectionMatrix * mvPosition;
    #include <clipping_planes_vertex>
  }
`;

const DECAL_FRAGMENT = /* glsl */ `
  uniform sampler2D atlas;
  varying vec2 decalUv;
  varying vec2 style;
  #include <clipping_planes_pars_fragment>
  void main() {
    #include <clipping_planes_fragment>
    float tile = floor(style.y + 0.5);
    vec2 cell = vec2(mod(tile, 4.0), floor(tile * 0.25));
    vec2 ink = texture2D(atlas, (cell + decalUv) * vec2(0.25, 0.5)).rg;
    vec3 color = vec3(0.022, 0.014, 0.010);
    if (tile == 5.0) color = vec3(0.102, 0.005, 0.010) * (1.0 + ink.g);
    if (tile == 2.0) color = mix(vec3(0.017, 0.015, 0.013), vec3(0.157, 0.148, 0.137), ink.g);
    if (tile == 3.0) color = mix(vec3(0.025, 0.015, 0.008), vec3(0.21, 0.12, 0.052), ink.g);
    if (tile == 4.0) color = mix(vec3(0.010, 0.012, 0.014), vec3(0.29, 0.31, 0.32), ink.g);
    gl_FragColor = vec4(color, ink.r * style.x);
    #include <colorspace_fragment>
  }
`;

interface Decal {
  readonly tick: number;
  readonly matrix: Matrix4;
  readonly opacity: number;
  readonly tile: number;
}

interface BurnDecal extends Decal {
  readonly extinguishedTick: number;
}

interface BulletDecal extends Decal {
  supersededTick: number;
}

/** All geometry is in Three world axes. Rotation is in the local receiver plane. */
function decal(
  tick: number, contact: WorldSurfaceContact, width: number, height: number, opacity: number, tile: number,
  angle: number, direction?: Point3,
): Decal {
  const [nx, ny, nz] = contact.normal;
  const normal = new Vector3(nx, nz, -ny).normalize();
  const [dx, dy, dz] = direction ?? [1, 0, 0];
  const tangent = new Vector3(dx, dz, -dy).projectOnPlane(normal);
  if (tangent.lengthSq() < 0.01) tangent.set(0, -1, 0).projectOnPlane(normal);
  if (tangent.lengthSq() < 0.01) tangent.set(0, 0, 1).projectOnPlane(normal);
  tangent.normalize().applyAxisAngle(normal, angle);
  const bitangent = new Vector3().crossVectors(normal, tangent);
  const [x, y, z] = contact.position;
  const matrix = new Matrix4().makeBasis(tangent.multiplyScalar(width), bitangent.multiplyScalar(height), normal)
    .setPosition(x + NORMAL_OFFSET * normal.x, z + NORMAL_OFFSET * normal.y, -y + NORMAL_OFFSET * normal.z);
  return { tick, matrix, opacity, tile };
}

class DecalBatch {
  private readonly style: InstancedBufferAttribute;
  readonly mesh: InstancedMesh<PlaneGeometry, ShaderMaterial>;
  private end = -1;

  constructor(material: ShaderMaterial, private readonly capacity: number, order: number) {
    this.style = new InstancedBufferAttribute(new Float32Array(capacity * 2), 2).setUsage(DynamicDrawUsage);
    const geometry = new PlaneGeometry(1, 1).setAttribute('decalStyle', this.style);
    this.mesh = new InstancedMesh(geometry, material, capacity);
    this.mesh.instanceMatrix.setUsage(DynamicDrawUsage);
    this.mesh.frustumCulled = false;
    this.mesh.renderOrder = order;
    this.clear();
  }

  clear(): void {
    this.end = -1;
    this.mesh.count = 0;
    this.mesh.visible = false;
  }

  staticMarks(marks: readonly Decal[], tick: number): void {
    const end = frameIndexAtTick(marks, tick) + 1;
    if (end === this.end) return;
    this.end = end;
    const first = Math.max(0, end - this.capacity);
    for (let i = first; i < end; i += 1) this.write(i - first, marks[i]!, 1);
    this.publish(end - first);
  }

  impacts(marks: readonly BulletDecal[], tick: number): void {
    const end = frameIndexAtTick(marks, tick) + 1;
    if (end === this.end) return;
    this.end = end;
    let first = end;
    let count = 0;
    while (first > 0 && count < this.capacity) {
      if (marks[--first]!.supersededTick > tick) count += 1;
    }
    let index = 0;
    for (let i = first; i < end; i += 1) {
      const mark = marks[i]!;
      if (mark.supersededTick > tick) this.write(index++, mark, 1);
    }
    this.publish(count);
  }

  burns(marks: readonly BurnDecal[], tick: number, fadeTicks: number): void {
    const end = frameIndexAtTick(marks, tick) + 1;
    let count = 0;
    // Count backwards so expired recent patches never displace older patches still burning.
    for (let i = end - 1; i >= 0 && count < this.capacity; i -= 1) {
      const patch = marks[i]!;
      if (tick < patch.extinguishedTick + fadeTicks) count += 1;
    }
    if (count === 0 && this.mesh.count === 0) return;
    let next = count;
    for (let i = end - 1; i >= 0 && next > 0; i -= 1) {
      const patch = marks[i]!;
      if (tick < patch.extinguishedTick + fadeTicks) {
        this.write(--next, patch, 1 - smoothstep(0, fadeTicks, tick - patch.extinguishedTick));
      }
    }
    this.publish(count);
  }

  dispose(): void {
    this.mesh.dispose();
    this.mesh.geometry.dispose();
  }

  private write(index: number, mark: Decal, fade: number): void {
    this.mesh.setMatrixAt(index, mark.matrix);
    this.style.setXY(index, mark.opacity * fade, mark.tile);
  }

  private publish(count: number): void {
    this.mesh.count = count;
    this.mesh.visible = count > 0;
    if (count > 0) this.mesh.instanceMatrix.needsUpdate = this.style.needsUpdate = true;
  }
}

type DecalReplay = Pick<ReplaySlice, 'frames' | 'heDetonations' | 'bulletTraces' | 'hurtEvents' | 'deathEvents' | 'tickRate'>;

interface RoundMarks {
  readonly start: number;
  readonly end: number;
  readonly fadeTicks: number;
  readonly scorches: readonly Decal[];
  readonly burns: readonly BurnDecal[];
  readonly bullets: readonly BulletDecal[];
  readonly blood: readonly Decal[];
}

export class WorldDecalRenderer {
  readonly root = new Group();
  private readonly atlas = decalAtlas();
  private readonly material: ShaderMaterial;
  private readonly scorch: DecalBatch;
  private readonly burn: DecalBatch;
  private readonly bullet: DecalBatch;
  private readonly blood: DecalBatch;
  private round: RoundMarks | null = null;
  private renderedTick = NaN;

  constructor(clippingPlanes: Plane[] | null = null) {
    this.material = new ShaderMaterial({
      uniforms: { atlas: { value: this.atlas } }, vertexShader: DECAL_VERTEX, fragmentShader: DECAL_FRAGMENT,
      transparent: true, depthWrite: false, toneMapped: false,
      clipping: clippingPlanes !== null, clippingPlanes,
      polygonOffset: true, polygonOffsetFactor: -1, polygonOffsetUnits: -1,
    });
    // Draw over existing authored overlays and beneath water and the smoke composite.
    this.scorch = new DecalBatch(this.material, SCORCH_CAPACITY, -0.9);
    this.burn = new DecalBatch(this.material, BURN_CAPACITY, -0.8);
    this.bullet = new DecalBatch(this.material, BULLET_CAPACITY, -0.7);
    this.blood = new DecalBatch(this.material, BLOOD_CAPACITY, -0.6);
    this.root.add(this.scorch.mesh, this.burn.mesh, this.bullet.mesh, this.blood.mesh);
  }

  /** Prepare outside the frame loop when the map or round changes. Use the whole round's
   * raw replay slice and absolute bounds so clips beginning mid-round inherit earlier marks. */
  setRound(replay: DecalReplay, roundStartTick: number, roundEndTick: number, surface: WorldSurfaceQuery): void {
    const scorches: Decal[] = [];
    const seen = new Set<string>();
    for (const blast of replay.heDetonations) {
      if (blast.tick < roundStartTick || blast.tick > roundEndTick) continue;
      const key = `${blast.entity_id}:${blast.tick}`;
      if (seen.has(key)) continue;
      seen.add(key);
      const floor = surface.ground(blast.position, HE_MAX_FLOOR_DROP);
      if (floor === null || blast.position[2] - floor.position[2] > HE_MAX_FLOOR_DROP) continue;
      const seed = seedOf(key);
      scorches.push(decal(blast.tick, floor, 58 + seed * 18, 55 + seed * 15, 0.65, SCORCH, seed * TAU));
    }
    this.round = {
      start: roundStartTick, end: roundEndTick, fadeTicks: INFERNO_FADE_SECONDS * replay.tickRate,
      scorches, burns: infernoFootprints(replay, roundStartTick, roundEndTick, surface),
      bullets: bulletMarks(replay, roundStartTick, roundEndTick, surface),
      blood: bloodMarks(replay, roundStartTick, roundEndTick, surface),
    };
    this.renderedTick = NaN;
    this.root.visible = false;
    this.scorch.clear(); this.burn.clear(); this.bullet.clear(); this.blood.clear();
  }

  update(currentTick: number, roundStartTick: number): void {
    const round = this.round;
    if (round === null || round.start !== roundStartTick || currentTick < round.start || currentTick > round.end) {
      this.root.visible = false;
      return;
    }
    this.root.visible = true;
    if (currentTick === this.renderedTick) return;
    this.renderedTick = currentTick;
    this.scorch.staticMarks(round.scorches, currentTick);
    this.burn.burns(round.burns, currentTick, round.fadeTicks);
    this.bullet.impacts(round.bullets, currentTick);
    this.blood.staticMarks(round.blood, currentTick);
  }

  dispose(): void {
    this.root.removeFromParent();
    this.scorch.dispose(); this.burn.dispose(); this.bullet.dispose(); this.blood.dispose();
    this.material.dispose(); this.atlas.dispose();
    this.round = null;
  }
}

interface InfernoSite {
  end: number;
  readonly cells: Set<string>;
  readonly patches: Decal[];
}

function receiverKey(position: Point3, cell: number): string {
  return `${Math.round(position[0] / cell)},${Math.round(position[1] / cell)},${Math.round(position[2] / cell)}`;
}

function infernoFootprints(replay: DecalReplay, start: number, end: number, surface: WorldSurfaceQuery): BurnDecal[] {
  const sites = new Map<string, InfernoSite>();
  for (let i = frameIndexAtTick(replay.frames, start - 1) + 1; i < replay.frames.length; i += 1) {
    const frame = replay.frames[i]!;
    if (frame.tick > end) break;
    for (const effect of frame.projectiles) {
      if (effect.phase !== 'effect' || !effect.active || effect.start_tick < start || frame.tick > effect.end_tick
        || (effect.kind !== 'inferno' && effect.kind !== 'molotov' && effect.kind !== 'incendiary')) continue;
      let site = sites.get(effect.id);
      if (site === undefined) {
        site = { end: effect.end_tick, cells: new Set(), patches: [] };
        sites.set(effect.id, site);
      }
      site.end = Math.max(site.end, effect.end_tick);
      for (const flame of effect.flames) {
        const key = receiverKey(flame, INFERNO_CELL);
        if (site.cells.has(key)) continue;
        site.cells.add(key);
        const floor = surface.ground(flame, INFERNO_MAX_FLOOR_DROP);
        if (floor === null) continue;
        const seed = seedOf(effect.id + key);
        site.patches.push(decal(frame.tick, floor, 37 + seed * 14, 38 + seed * 12, 0.36, BURN, seed * TAU));
      }
    }
  }
  const burns: BurnDecal[] = [];
  for (const site of sites.values()) for (const patch of site.patches) burns.push({ ...patch, extinguishedTick: site.end + 1 });
  return burns.sort((a, b) => a.tick - b.tick);
}

function bulletMarks(replay: DecalReplay, start: number, end: number, surface: WorldSurfaceQuery): BulletDecal[] {
  const marks: BulletDecal[] = [];
  const latest = new Map<string, BulletDecal>();
  for (let i = frameIndexAtTick(replay.bulletTraces, start - 1) + 1; i < replay.bulletTraces.length; i += 1) {
    const shot = replay.bulletTraces[i]!;
    if (shot.tick > end) break;
    const contact = bulletSurfaceContact(shot, surface);
    if (contact === null) continue;
    const key = `${receiverKey(contact.position, 1)}:${receiverKey(contact.normal, 0.5)}`;
    const previous = latest.get(key);
    if (previous?.tick === shot.tick) continue;
    // Repeated strikes on the same surface renew one chip without changing its shape.
    // Each occurrence keeps its own interval so older capped chips can reappear on rewind.
    let shape: Decal;
    if (previous === undefined) {
      const seed = seedOf(key);
      const tile = BULLET_MATERIALS[contact.material ?? 'concrete'];
      shape = decal(shot.tick, contact, (tile === WOOD ? 5.6 : 3.5) + seed * 1.8, 3.1 + seed * 1.6,
        0.88, tile, seed * TAU);
    } else {
      previous.supersededTick = shot.tick;
      shape = previous;
    }
    const mark = { ...shape, tick: shot.tick, supersededTick: Infinity };
    latest.set(key, mark);
    marks.push(mark);
  }
  return marks;
}

interface BloodEvent {
  readonly tick: number;
  readonly victim_player_id: string;
  readonly attacker_player_id: string | null;
  readonly headshot: boolean;
}

function playerAt(frames: readonly ReplayFrameRecord[], tick: number, id: string, maxAge: number): ReplayPlayerRecord | undefined {
  for (let i = frameIndexAtTick(frames, tick); i >= 0; i -= 1) {
    const frame = frames[i]!;
    if (tick - frame.tick > maxAge) break;
    const player = frame.players.find((entry) => entry.id === id && entry.alive);
    if (player !== undefined) return player;
  }
  return undefined;
}

function bloodMarks(replay: DecalReplay, start: number, end: number, surface: WorldSurfaceQuery): Decal[] {
  const events = new Map<string, { event: BloodEvent; size: number }>();
  const add = (event: BloodEvent, size: number) => {
    if (event.tick < start || event.tick > end) return;
    const key = `${event.tick}:${event.victim_player_id}`;
    if ((events.get(key)?.size ?? 0) < size) events.set(key, { event, size });
  };
  for (const event of replay.hurtEvents) {
    if (event.damage > 0) add(event, event.headshot ? 23 : 11 + 8 * clamp01(event.damage / 65));
  }
  for (const event of replay.deathEvents) add(event, event.headshot ? 38 : 29);
  const marks: Decal[] = [];
  for (const [key, { event, size }] of events) {
    const maxAge = Math.min(event.tick - start, replay.tickRate * 0.3);
    const victim = playerAt(replay.frames, event.tick, event.victim_player_id, maxAge);
    if (victim === undefined) continue;
    const attacker = event.attacker_player_id === null ? undefined : playerAt(replay.frames, event.tick, event.attacker_player_id, maxAge);
    const [x, y, z] = victim.position;
    const seed = seedOf(key);
    const ax = x - (attacker?.position[0] ?? x), ay = y - (attacker?.position[1] ?? y);
    const length = Math.hypot(ax, ay);
    const dx = length > 1 ? ax / length : Math.cos(seed * TAU);
    const dy = length > 1 ? ay / length : Math.sin(seed * TAU);
    const height = z + Math.max(36, (event.headshot ? 64 : 48) - victim.duck * 15);
    const wall = length > 1 ? surface.trace([x, y, height], [x + dx * 24, y + dy * 24, height]) : null;
    if (wall !== null && Math.abs(wall.normal[2]) < 0.55) {
      marks.push(decal(event.tick, wall, size * 0.78, size, 0.69, BLOOD, (seed - 0.5) * 0.46, [dx, dy, -0.8]));
      continue;
    }
    const floor = surface.ground([x + dx * (size * 0.24), y + dy * (size * 0.24), z], 42) ?? surface.ground(victim.position, 42);
    if (floor !== null) marks.push(decal(event.tick, floor, size, size * 0.76, 0.72, BLOOD, (seed - 0.5) * 0.32, [dx, dy, 0]));
  }
  return marks.sort((a, b) => a.tick - b.tick);
}
