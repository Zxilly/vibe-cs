import {
  BackSide, Box3, BoxGeometry, BufferGeometry, CustomBlending, DstColorFactor, DynamicDrawUsage, Float32BufferAttribute, Group,
  InstancedBufferAttribute, InstancedMesh, Matrix4, Mesh, OneFactor, PlaneGeometry, Ray, ShaderMaterial,
  SrcColorFactor, Vector3, ZeroFactor, type Plane, type Texture,
} from 'three';

import type { MapBatch, MapMaterial, MapScene } from '../../data/mapSceneBinary';
import type { NativeUtilitySpriteBundle } from '../../data/utilitySprites';
import type { ReplayBulletTrace, ReplayDeathEvent, ReplayFrameRecord, ReplayHurtEvent, ReplayPlayerRecord } from '../../shared/desktop/dto';
import { frameIndexAtTick, type ReplaySlice } from '../map/replayModel';
import { mapBatchBounds } from './mapBatchBounds';
import { mapActorProbeUniforms } from './mapActorProbes';
import { effectLighting, EFFECT_PROBE_GLSL } from './mapAmbientEffects';
import { createTexture } from './mapSceneTextures';
import { solvePovEyeHeight } from './povOptics';
import type { Point3 } from './sceneMath';
import { clamp01, seedOf, smoothstep, TAU } from './utilityParticles';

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

type ReceiverTriangleVisitor = (a: Vector3, b: Vector3, c: Vector3, twoSided: boolean) => void;

interface DecalSurface extends WorldSurfaceQuery {
  /** Visit opaque Source-space triangles in the footprint's bounding box. */
  visitTriangles(bounds: Box3, visit: ReceiverTriangleVisitor): void;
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

type ReceiverBatch = Pick<MapBatch, 'material' | 'overlay' | 'positions' | 'indices' | 'sections'>;
type ReceiverMap = Pick<MapScene, 'origin' | 'step'> & {
  readonly batches: readonly ReceiverBatch[];
  readonly materials: readonly Pick<MapMaterial, 'alpha' | 'water' | 'twoSided'>[];
};

interface ReceiverSection {
  readonly bounds: Box3;
  readonly centre: Vector3;
  readonly batch: ReceiverBatch;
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
export class MapDecalSurface implements DecalSurface {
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

  constructor(private readonly map: ReceiverMap) {
    const sections: ReceiverSection[] = [];
    const { origin, step } = map;
    const add = (batch: ReceiverBatch, start: number, end: number, min: Point3, max: Point3) => {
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

  visitTriangles(bounds: Box3, visit: ReceiverTriangleVisitor): void {
    const visitNode = (node: ReceiverNode) => {
      if (!bounds.intersectsBox(node.bounds)) return;
      if (node.children !== undefined) {
        for (const child of node.children) visitNode(child);
        return;
      }
      for (const section of node.sections!) {
        if (!bounds.intersectsBox(section.bounds)) continue;
        const { batch, start, end } = section;
        const { twoSided } = this.map.materials[batch.material]!;
        for (let i = start; i < end; i += 3) {
          this.vertex(this.a, batch.positions, batch.indices[i]!);
          this.vertex(this.b, batch.positions, batch.indices[i + 1]!);
          this.vertex(this.c, batch.positions, batch.indices[i + 2]!);
          visit(this.a, this.b, this.c, twoSided);
        }
      }
    };
    visitNode(this.root);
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
const SCORCH_CAPACITY = 64;
const BURN_CAPACITY = 384;
const SCORCH = 0, BURN = 1, CONCRETE = 2, WOOD = 3, METAL = 4;
const DECAL_TEXTURES = ['heScorch', 'molotovScorch', 'concreteDecal', 'woodDecal', 'metalDecal', 'bloodDecal'] as const;
const BULLET_MATERIALS = { concrete: CONCRETE, wood: WOOD, metal: METAL } as const;
const NORMAL_OFFSET = 0.14;

export const projectedScorchByScene = new WeakMap<object, InstancedMesh>();

const DECAL_VERTEX = /* glsl */ `
  attribute vec2 decalStyle;
  varying vec2 decalUv;
  varying vec2 style;
  #ifdef BLOOD_MARKS
  attribute float bloodBirth;
  attribute vec4 bloodProjection;
  attribute vec3 bloodNormal;
  attribute vec3 bloodTangent;
  varying float birth;
  varying vec4 projection;
  varying vec3 projectorNormal;
  varying vec3 projectorTangent;
  varying vec3 receiver;
  #endif
  #ifdef PROJECTED_SCORCH
  varying vec4 projected;
  varying mat4 projector;
  #endif
  #include <clipping_planes_pars_vertex>
  void main() {
    decalUv = uv;
    style = decalStyle;
    vec4 localPosition = vec4(position, 1.0);
    #ifdef USE_INSTANCING
      localPosition = instanceMatrix * localPosition;
    #endif
    vec4 mvPosition = modelViewMatrix * localPosition;
    gl_Position = projectionMatrix * mvPosition;
    #ifdef BLOOD_MARKS
    birth = bloodBirth;
    projection = bloodProjection;
    projectorNormal = bloodNormal;
    projectorTangent = bloodTangent;
    receiver = (modelMatrix * localPosition).xyz;
    #endif
    #ifdef PROJECTED_SCORCH
    projected = gl_Position;
    projector = modelMatrix * instanceMatrix;
    #endif
    #include <clipping_planes_vertex>
  }
`;

const DECAL_FRAGMENT = /* glsl */ `
  uniform bool hasDecals;
  ${DECAL_TEXTURES.map((key) => `uniform sampler2D ${key};`).join('\n  ')}
  varying vec2 decalUv;
  varying vec2 style;
  #ifdef BLOOD_MARKS
  uniform float decalTime;
  uniform vec3 sunDirection;
  uniform vec3 sunColor;
  uniform sampler2D bloodNormalAtlas;
  uniform bool hasBloodNormal;
  varying float birth;
  varying vec4 projection;
  varying vec3 projectorNormal;
  varying vec3 projectorTangent;
  varying vec3 receiver;
  ${EFFECT_PROBE_GLSL}
  vec2 bloodTileUv(vec2 uv, float tile) {
    // Clamp at the center of the boundary texel to isolate both VTEX mips.
    const float halfTexel = 0.5 / 512.0;
    vec2 p = clamp(uv, vec2(halfTexel), vec2(1.0 - halfTexel));
    return vec2((p.x + tile) * 0.5, p.y);
  }
  #endif
  #ifdef PROJECTED_SCORCH
  uniform highp sampler2D projectionDepth;
  uniform bool hasProjectionDepth;
  uniform mat4 inverseViewProjection;
  varying vec4 projected;
  varying mat4 projector;

  vec3 reconstructReceiver(vec2 uv) {
    float depth = texture2D(projectionDepth, uv).r;
    vec4 world = inverseViewProjection * vec4(uv * 2.0 - 1.0, depth * 2.0 - 1.0, 1.0);
    return world.xyz / world.w;
  }
  #endif
  #include <clipping_planes_pars_fragment>
  void main() {
    #include <clipping_planes_fragment>
    if (!hasDecals) discard;
    vec2 uv = vec2(decalUv.x, 1.0 - decalUv.y);
    #ifdef PROJECTED_SCORCH
      if (!hasProjectionDepth) discard;
      vec2 screen = projected.xy / projected.w * 0.5 + 0.5;
      vec3 receiver = reconstructReceiver(screen);
      vec3 px = projector[0].xyz, py = projector[1].xyz, pz = projector[2].xyz;
      vec3 delta = receiver - projector[3].xyz;
      vec3 local = vec3(dot(delta, px) / dot(px, px), -dot(delta, py) / dot(py, py),
        dot(delta, pz) / dot(pz, pz)) + 0.5;
      if (any(lessThan(local, vec3(0.0))) || any(greaterThan(local, vec3(1.0)))) discard;

      // 44-0 chooses the smaller height difference on each screen axis.
      vec2 stepUv = 1.0 / vec2(textureSize(projectionDepth, 0));
      vec3 left = receiver - reconstructReceiver(screen - vec2(stepUv.x, 0.0));
      vec3 right = reconstructReceiver(screen + vec2(stepUv.x, 0.0)) - receiver;
      vec3 down = receiver - reconstructReceiver(screen - vec2(0.0, stepUv.y));
      vec3 up = reconstructReceiver(screen + vec2(0.0, stepUv.y)) - receiver;
      vec3 dx = abs(left.y) < abs(right.y) ? left : right;
      vec3 dy = abs(down.y) < abs(up.y) ? down : up;
      const float cutoffBias = cos(radians(60.0));
      const float cutoffScale = 1.0 / (cos(radians(55.0)) - cutoffBias);
      float gain = (dot(normalize(cross(dx, dy)), normalize(pz)) - cutoffBias) * cutoffScale;
      vec4 texel = texture2D(molotovScorch, local.xy);
      float alpha = style.x * texel.a * min(gain, 1.0);
      if (alpha < 1.0 / 255.0) discard;
      gl_FragColor = vec4(mix(vec3(0.5), texel.rgb, alpha), 1.0);
    #elif defined(BLOOD_MARKS)
      float age = max(0.0, decalTime - birth);
      vec3 local = vec3(uv, projection.z);
      if (projection.w < 0.0) local.x = 1.0 - local.x;
      vec4 ink = texture2D(bloodDecal, hasBloodNormal ? bloodTileUv(uv, 0.0) : uv);
      float facing = dot(normalize(projectorNormal), cameraPosition - receiver) / 10.0;
      if (facing < 0.0) discard;
      float alpha = ink.a * min(facing, 1.0);
      if (alpha < 1.0 / 255.0) discard;
      bool aging = age < 10.0 || style.x < 0.98;
      float weight = clamp(ink.r * alpha, 0.0, 1.0) * (1.0 - length(local - 0.5));
      float shift = weight * (aging ? clamp(sqrt(0.1 * age), 0.0, 1.0) - 0.5 : 1.0) * -60.0;
      vec3 agedLocal = (local + vec3(projection.xy, 0.0) * shift - 0.5) * (1.0 + 0.02 * shift) + 0.5;
      vec2 normalUv = agedLocal.xy;
      if (projection.w < 0.0) normalUv.x = 1.0 - normalUv.x;
      vec3 authoredNormal = hasBloodNormal ? texture2D(bloodNormalAtlas, bloodTileUv(normalUv, 1.0)).rgb
        : vec3(128.0 / 255.0, 128.0 / 255.0, 0.15);
      float coverage = pow(clamp((alpha - 0.86) * 6.25, 0.0, 1.0), 2.0);
      float dried = 1.0;
      if (aging) {
        float spread = clamp(age * (25.0 / 3.0) + (pow(alpha, 0.2) - 1.0) * 24.0
          - length(vec2(0.5) - agedLocal.xy) * 2.0, 0.0, 1.0);
        dried = smoothstep(0.0, 1.0, clamp((age - 2.0) * 0.125 - alpha + 1.0, 0.0, 1.0))
          * (1.0 + (1.0 - style.x) * 0.2);
        float wet = mix(clamp((alpha - 1.0 + spread) / (spread + 0.01), 0.0, 1.0), alpha, spread);
        coverage = pow(clamp((wet - clamp(dried * 0.86, 0.0, 1.0))
          / (1.01 - clamp(dried * 0.85, 0.0, 1.0)), 0.0, 1.0), 2.0);
      }
      vec3 normalTS = sourceOctahedralNormal(authoredNormal.rg);
      vec3 projectorZ = normalize(projectorNormal);
      vec3 projectorX = normalize(projectorTangent);
      vec3 projectorY = normalize(cross(projectorZ, projectorX));
      vec3 mappedNormal = mat3(projectorX, projectorY, projectorZ) * normalTS;
      vec3 n = mix(projectorZ, mappedNormal, clamp((coverage - 0.75) * 4.0, 0.0, 1.0));
      float roughness = mix(authoredNormal.b, 0.6, dried);
      vec4 probe = evaluateDirectionalActorProbe(receiver, n);
      float nl = max(dot(n, sunDirection), 0.0);
      vec3 direct = sunColor * (nl * probe.a);
      vec3 specular = vec3(0.0);
      if (nl > 0.0) {
        vec3 h = normalize(sunDirection + normalize(cameraPosition - receiver - mappedNormal));
        float nh = dot(n, h);
        float lh = max(0.0, dot(sunDirection, h));
        float r2 = roughness * roughness, r4 = r2 * r2;
        float d = nh * nh * (r4 - 1.0) + 1.0;
        specular = direct * (0.04 * 0.2 * r4 / max(1e-6, d * d * lh * lh * (roughness * 4.0 + 2.0)));
      }
      gl_FragColor = vec4(ink.rgb * (probe.rgb + direct + vec3(0.1)) + specular, coverage);
      #include <colorspace_fragment>
    #else
      float tile = floor(style.y + 0.5);
      bool modulated = tile == ${CONCRETE}.0 || tile == ${WOOD}.0;
      vec4 ink = vec4(0.0);
      ${DECAL_TEXTURES.filter(key => key !== 'bloodDecal').map((key, i) => `if (tile == ${i}.0) ink = texture2D(${key}, uv);`).join('\n      ')}
      #ifdef MODULATED_BULLET_MARKS
        if (!modulated) discard;
        // The concrete and wood csgo_decalmodulate materials author neutral gray at byte 128.
        gl_FragColor = vec4(mix(vec3(1.0), ink.rgb * (255.0 / 128.0), style.x), 1.0);
      #else
        if (modulated) discard;
        gl_FragColor = vec4(ink.rgb, ink.a * style.x);
        #include <colorspace_fragment>
      #endif
    #endif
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
  const matrix = new Matrix4().makeBasis(tangent.multiplyScalar(width), bitangent.multiplyScalar(height),
    normal.clone().multiplyScalar(tile === BURN ? 32 : 1))
    .setPosition(x + NORMAL_OFFSET * normal.x, z + NORMAL_OFFSET * normal.y, -y + NORMAL_OFFSET * normal.z);
  return { tick, matrix, opacity, tile };
}

class DecalBatch {
  private readonly style: InstancedBufferAttribute;
  readonly mesh: InstancedMesh<BufferGeometry, ShaderMaterial>;
  private end = -1;

  constructor(material: ShaderMaterial, private readonly capacity: number, order: number, projected = false) {
    this.style = new InstancedBufferAttribute(new Float32Array(capacity * 2), 2).setUsage(DynamicDrawUsage);
    const geometry = (projected ? new BoxGeometry() : new PlaneGeometry(1, 1)).setAttribute('decalStyle', this.style);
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
  readonly tickRate: number;
  readonly scorches: readonly Decal[];
  readonly burns: readonly BurnDecal[];
  readonly bullets: readonly BulletDecal[];
  readonly blood: readonly BloodDrawRange[];
}

export class WorldDecalRenderer {
  readonly root = new Group();
  private readonly textures = DECAL_TEXTURES.map(() => ({ value: null as Texture | null }));
  private readonly hasDecals = { value: false };
  private sprites: NativeUtilitySpriteBundle | null = null;
  private readonly material: ShaderMaterial;
  private readonly modulatedMaterial: ShaderMaterial;
  private readonly burnMaterial: ShaderMaterial;
  private readonly scorch: DecalBatch;
  private readonly burn: DecalBatch;
  private readonly bullet: DecalBatch;
  private readonly modulatedBullets: InstancedMesh<BufferGeometry, ShaderMaterial>;
  private readonly blood: Mesh<BufferGeometry, ShaderMaterial>;
  private round: RoundMarks | null = null;
  private renderedTick = NaN;
  private scene: object | null = null;
  private readonly decalTime = { value: 0 };
  private readonly bloodNormal = { value: null as Texture | null };
  private readonly hasBloodNormal = { value: false };

  constructor(clippingPlanes: Plane[] | null = null) {
    this.material = new ShaderMaterial({
      uniforms: { hasDecals: this.hasDecals,
        ...Object.fromEntries(DECAL_TEXTURES.map((id, i) => [id, this.textures[i]!])) },
      vertexShader: DECAL_VERTEX, fragmentShader: DECAL_FRAGMENT,
      transparent: true, depthWrite: false, toneMapped: false,
      clipping: clippingPlanes !== null, clippingPlanes,
      polygonOffset: true, polygonOffsetFactor: -1, polygonOffsetUnits: -1,
    });
    // Draw over existing authored overlays and beneath water and the smoke composite.
    this.scorch = new DecalBatch(this.material, SCORCH_CAPACITY, -0.9);
    this.burnMaterial = this.material.clone();
    const projectionDepth = { value: null as Texture | null };
    const hasProjectionDepth = { value: false };
    const inverseViewProjection = new Matrix4();
    this.burnMaterial.uniforms = {
      ...this.material.uniforms, projectionDepth, hasProjectionDepth, inverseViewProjection: { value: inverseViewProjection },
    };
    this.burnMaterial.defines = { PROJECTED_SCORCH: 1 };
    this.burnMaterial.side = BackSide;
    this.burnMaterial.depthTest = false;
    this.burnMaterial.polygonOffset = false;
    this.burnMaterial.clipping = false;
    this.burnMaterial.clippingPlanes = null;
    this.burnMaterial.blending = CustomBlending;
    this.burnMaterial.blendSrc = DstColorFactor;
    this.burnMaterial.blendDst = SrcColorFactor;
    this.burnMaterial.blendSrcAlpha = ZeroFactor;
    this.burnMaterial.blendDstAlpha = OneFactor;
    this.burn = new DecalBatch(this.burnMaterial, BURN_CAPACITY, -0.8, true);
    this.burn.mesh.onBeforeRender = (renderer, scene, camera) => {
      const depth = effectLighting.get(scene)?.depth.value ?? null;
      const readable = depth !== null && renderer.getRenderTarget()?.depthTexture !== depth;
      projectionDepth.value = readable ? depth : null;
      hasProjectionDepth.value = readable;
      inverseViewProjection.multiplyMatrices(camera.matrixWorld, camera.projectionMatrixInverse);
      this.burnMaterial.uniformsNeedUpdate = true;
    };
    this.bullet = new DecalBatch(this.material, BULLET_CAPACITY, -0.7);
    const bloodMaterial = this.material.clone();
    const sunDirection = new Vector3(0, 1, 0), sunColor = new Vector3();
    bloodMaterial.uniforms = {
      ...this.material.uniforms, ...mapActorProbeUniforms(), decalTime: this.decalTime,
      bloodNormalAtlas: this.bloodNormal, hasBloodNormal: this.hasBloodNormal,
      sunDirection: { value: sunDirection }, sunColor: { value: sunColor },
    };
    bloodMaterial.defines = { BLOOD_MARKS: 1 };
    this.blood = new Mesh(new BufferGeometry(), bloodMaterial);
    this.blood.onBeforeRender = (_renderer, scene) => {
      const lighting = effectLighting.get(scene);
      if (lighting === undefined) return;
      const { sunDirection: direction, sunColor: color } = lighting.map.lighting;
      sunDirection.set(direction[0], direction[2], -direction[1]);
      sunColor.set(...color);
      Object.assign(bloodMaterial.uniforms, lighting.uniforms);
    };
    this.blood.frustumCulled = false;
    this.blood.renderOrder = -0.6;
    this.blood.visible = false;
    this.modulatedMaterial = this.material.clone();
    this.modulatedMaterial.uniforms = this.material.uniforms;
    this.modulatedMaterial.defines = { MODULATED_BULLET_MARKS: 1 };
    this.modulatedMaterial.blending = CustomBlending;
    this.modulatedMaterial.blendSrc = DstColorFactor;
    this.modulatedMaterial.blendDst = ZeroFactor;
    this.modulatedMaterial.blendSrcAlpha = ZeroFactor;
    this.modulatedMaterial.blendDstAlpha = OneFactor;
    this.modulatedBullets = new InstancedMesh(this.bullet.mesh.geometry, this.modulatedMaterial, BULLET_CAPACITY);
    this.modulatedBullets.instanceMatrix = this.bullet.mesh.instanceMatrix;
    this.modulatedBullets.count = 0;
    this.modulatedBullets.frustumCulled = false;
    this.modulatedBullets.renderOrder = -0.71;
    this.bullet.mesh.add(this.modulatedBullets);
    this.root.add(this.scorch.mesh, this.burn.mesh, this.bullet.mesh, this.blood);
  }

  setNativeSprites(sprites: NativeUtilitySpriteBundle | null): void {
    if (this.sprites === sprites) return;
    this.sprites = sprites;
    this.hasDecals.value = sprites !== null;
    this.bloodNormal.value?.dispose();
    const blood = sprites?.native.textures.bloodDecal;
    const level = blood?.mips[0];
    this.hasBloodNormal.value = level?.width === 1024 && level.height === 512;
    this.bloodNormal.value = blood !== undefined && this.hasBloodNormal.value ? createTexture(blood, false, 'clamp') : null;
    for (const [i, id] of DECAL_TEXTURES.entries()) {
      const uniform = this.textures[i]!;
      uniform.value?.dispose();
      const srgb = id !== 'concreteDecal' && id !== 'woodDecal';
      uniform.value = sprites === null ? null : createTexture(sprites.native.textures[id], srgb, 'clamp');
    }
  }

  /** Prepare outside the frame loop when the map or round changes. Use the whole round's
   * raw replay slice and absolute bounds so clips beginning mid-round inherit earlier marks. */
  setRound(replay: DecalReplay, roundStartTick: number, roundEndTick: number, surface: DecalSurface): void {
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
    const { geometry, ranges } = bloodMarks(replay, roundStartTick, roundEndTick, surface);
    this.blood.geometry.dispose();
    this.blood.geometry = geometry;
    this.blood.visible = false;
    this.round = {
      start: roundStartTick, end: roundEndTick, tickRate: replay.tickRate, fadeTicks: INFERNO_FADE_SECONDS * replay.tickRate,
      scorches, burns: infernoFootprints(replay, roundStartTick, roundEndTick, surface),
      bullets: bulletMarks(replay, roundStartTick, roundEndTick, surface),
      blood: ranges,
    };
    this.renderedTick = NaN;
    this.root.visible = false;
    this.scorch.clear(); this.burn.clear(); this.bullet.clear();
  }

  update(currentTick: number, roundStartTick: number): void {
    if (this.scene !== this.root.parent) {
      if (this.scene !== null) projectedScorchByScene.delete(this.scene);
      this.scene = this.root.parent;
      if (this.scene !== null) projectedScorchByScene.set(this.scene, this.burn.mesh);
    }
    const round = this.round;
    if (round === null || round.start !== roundStartTick || currentTick < round.start || currentTick > round.end) {
      this.root.visible = false;
      return;
    }
    this.root.visible = true;
    if (currentTick === this.renderedTick) return;
    this.renderedTick = currentTick;
    this.decalTime.value = (currentTick - round.start) / round.tickRate;
    this.scorch.staticMarks(round.scorches, currentTick);
    this.burn.burns(round.burns, currentTick, round.fadeTicks);
    this.bullet.impacts(round.bullets, currentTick);
    this.modulatedBullets.count = this.bullet.mesh.count;
    const bloodCount = round.blood[frameIndexAtTick(round.blood, currentTick)]?.vertexCount ?? 0;
    this.blood.geometry.setDrawRange(0, bloodCount);
    this.blood.visible = bloodCount > 0;
  }

  dispose(): void {
    if (this.scene !== null) projectedScorchByScene.delete(this.scene);
    this.root.removeFromParent();
    this.scorch.dispose(); this.burn.dispose(); this.bullet.dispose();
    this.blood.geometry.dispose();
    this.blood.material.dispose();
    this.setNativeSprites(null);
    this.modulatedBullets.dispose();
    this.modulatedMaterial.dispose();
    this.burnMaterial.dispose();
    this.material.dispose();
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
  return burns.toSorted((a, b) => a.tick - b.tick);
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

type BloodEvent = ReplayHurtEvent | ReplayDeathEvent;

interface BloodDrawRange {
  readonly tick: number;
  readonly vertexCount: number;
}

const BLOOD_TRACE_DISTANCE = 168;
const BLOOD_RECEIVER_DEPTH = 1;
const BLOOD_BURST_SECONDS = 0.45;

function playerAt(frames: readonly ReplayFrameRecord[], tick: number, id: string, maxAge: number): ReplayPlayerRecord | undefined {
  for (let i = frameIndexAtTick(frames, tick); i >= 0; i -= 1) {
    const frame = frames[i]!;
    if (tick - frame.tick > maxAge) break;
    const player = frame.players.find((entry) => entry.id === id && entry.alive);
    if (player !== undefined) return player;
  }
  return undefined;
}

function hitgroupHeight(event: BloodEvent, duck: number): number {
  if (event.headshot || event.hitgroup === 1) return 64 - 18 * duck;
  if (event.hitgroup === 3) return 41 - 13 * duck;
  if (event.hitgroup === 6 || event.hitgroup === 7) return 22 - 5 * duck;
  if (event.hitgroup === 8) return 58 - 16 * duck;
  return 50 - 15 * duck;
}

/** ARPL traces have no actor ID. Associate by tick, shooter eye and distance to the finite victim segment. */
function matchedBloodTrace(traces: readonly ReplayBulletTrace[], tick: number, eye: Vector3, impact: Vector3) {
  let best: { direction: Vector3; position: Vector3 } | undefined;
  let score = Infinity;
  const origin = new Vector3(), direction = new Vector3(), position = new Vector3();
  for (let i = frameIndexAtTick(traces, tick - 1) + 1; i < traces.length && traces[i]!.tick === tick; i += 1) {
    const shot = traces[i]!;
    origin.fromArray(shot.start);
    const eyeDistance = origin.distanceToSquared(eye);
    if (eyeDistance > 24 ** 2) continue;
    direction.fromArray(shot.end).sub(origin);
    const length = direction.length();
    if (length === 0) continue;
    direction.divideScalar(length);
    const along = position.copy(impact).sub(origin).dot(direction);
    if (along < 0 || along > length + 12) continue;
    position.copy(origin).addScaledVector(direction, Math.min(along, length));
    const miss = position.distanceToSquared(impact);
    if (miss > 22 ** 2 || eyeDistance + miss >= score) continue;
    score = eyeDistance + miss;
    best = { direction: direction.clone(), position: position.clone() };
  }
  return best;
}

function bloodImpact(replay: DecalReplay, start: number, event: BloodEvent) {
  const ragdoll = 'weapon_item' in event ? event.ragdoll : null;
  const maxAge = Math.min(event.tick - start, replay.tickRate * 0.3);
  const victim = playerAt(replay.frames, event.tick, event.victim_player_id, maxAge);
  const feet = ragdoll?.victim_position ?? victim?.position;
  if (feet === undefined) return null;
  const attacker = event.attacker_player_id === null ? undefined : playerAt(replay.frames, event.tick, event.attacker_player_id, maxAge);
  const attackerFeet = ragdoll?.attacker_position ?? attacker?.position;
  const recordedImpact = ragdoll?.impact_position;
  const position = new Vector3(...(recordedImpact ?? feet));
  if (recordedImpact == null) position.z += hitgroupHeight(event, victim?.duck ?? 0);
  const direction = new Vector3();
  if (attackerFeet !== undefined && event.attacker_player_id !== event.victim_player_id) {
    const eye = new Vector3(...attackerFeet);
    eye.z += solvePovEyeHeight(attacker?.duck ?? 0, attacker?.motion?.eye_offset_z);
    const trace = matchedBloodTrace(replay.bulletTraces, event.tick, eye, position);
    if (trace !== undefined) {
      direction.copy(trace.direction);
      if (recordedImpact == null) position.copy(trace.position);
    } else {
      const origin = recordedImpact != null && ragdoll?.attacker_position != null
        ? new Vector3(...ragdoll.attacker_position) : eye;
      direction.subVectors(position, origin).normalize();
    }
  }
  return { position, direction, feet };
}

/** Clip a receiver polygon against a plane in footprint coordinates, preserving receiver depth. */
function clipBloodPolygon(polygon: readonly Vector3[], axis: 'x' | 'y' | 'z', limit: number, sign: number): Vector3[] {
  if (polygon.length === 0) return [];
  const clipped: Vector3[] = [];
  let previous = polygon.at(-1)!;
  for (const point of polygon) {
    const before = sign * (previous[axis] - limit), after = sign * (point[axis] - limit);
    if ((before < 0) !== (after < 0)) clipped.push(previous.clone().lerp(point, before / (before - after)));
    if (after >= 0) clipped.push(point);
    previous = point;
  }
  return clipped;
}

interface BloodVertices {
  readonly position: number[];
  readonly uv: number[];
  readonly style: number[];
  readonly births: number[];
  readonly projection: number[];
  readonly normals: number[];
  readonly tangents: number[];
}

function appendBloodDecal(
  vertices: BloodVertices, surface: DecalSurface, contact: WorldSurfaceContact, width: number, height: number,
  direction: Vector3, angle: number, mirror: boolean, opacity: number, density: number, birth: number,
): void {
  const centre = new Vector3(...contact.position);
  const normal = new Vector3(...contact.normal);
  const tangent = direction.clone().projectOnPlane(normal);
  if (tangent.lengthSq() < 0.01) tangent.set(0, 0, -1).projectOnPlane(normal);
  if (tangent.lengthSq() < 0.01) tangent.set(1, 0, 0).projectOnPlane(normal);
  tangent.normalize().applyAxisAngle(normal, angle);
  const across = new Vector3().crossVectors(normal, tangent);
  const halfWidth = width * 0.5, halfHeight = height * 0.5;
  const bounds = new Box3().setFromCenterAndSize(centre, new Vector3(
    Math.abs(tangent.x) * width + Math.abs(across.x) * height,
    Math.abs(tangent.y) * width + Math.abs(across.y) * height,
    Math.abs(tangent.z) * width + Math.abs(across.z) * height,
  )).expandByScalar(BLOOD_RECEIVER_DEPTH);
  const relative = new Vector3(), faceNormal = new Vector3(), edge = new Vector3();
  const local = (point: Vector3) => {
    relative.subVectors(point, centre);
    return new Vector3(relative.dot(tangent), relative.dot(across), relative.dot(normal));
  };
  const emit = ({ x, y, z }: Vector3) => {
    relative.copy(centre).addScaledVector(tangent, x).addScaledVector(across, y)
      .addScaledVector(normal, z + NORMAL_OFFSET);
    vertices.position.push(relative.x, relative.z, -relative.y);
    vertices.uv.push(0.5 + (mirror ? -x : x) / width, 0.5 + y / height);
    vertices.style.push(opacity, density);
    vertices.births.push(birth);
    vertices.projection.push(-tangent.z / width, across.z / height, 0.5 + z / 10, mirror ? -1 : 1);
    vertices.normals.push(normal.x, normal.z, -normal.y);
    vertices.tangents.push(tangent.x, tangent.z, -tangent.y);
  };
  surface.visitTriangles(bounds, (a, b, c, twoSided) => {
    const alignment = faceNormal.subVectors(b, a).cross(edge.subVectors(c, a)).normalize().dot(normal);
    if (alignment < 0.94 && (!twoSided || alignment > -0.94)) return;
    let polygon = alignment > 0 ? [local(a), local(b), local(c)] : [local(a), local(c), local(b)];
    polygon = clipBloodPolygon(polygon, 'z', -BLOOD_RECEIVER_DEPTH, 1);
    polygon = clipBloodPolygon(polygon, 'z', BLOOD_RECEIVER_DEPTH, -1);
    polygon = clipBloodPolygon(polygon, 'x', -halfWidth, 1);
    polygon = clipBloodPolygon(polygon, 'x', halfWidth, -1);
    polygon = clipBloodPolygon(polygon, 'y', -halfHeight, 1);
    polygon = clipBloodPolygon(polygon, 'y', halfHeight, -1);
    for (let i = 1; i + 1 < polygon.length; i += 1) {
      emit(polygon[0]!);
      emit(polygon[i]!);
      emit(polygon[i + 1]!);
    }
  });
}

function bloodMarks(replay: DecalReplay, start: number, end: number, surface: DecalSurface) {
  const events = new Map<string, BloodEvent>();
  const keyOf = (event: BloodEvent) => `${event.tick}:${event.victim_player_id}:${event.attacker_player_id}`;
  const inRound = (event: BloodEvent) => event.tick >= start && event.tick <= end;
  for (const hurt of replay.hurtEvents) {
    if (!inRound(hurt) || hurt.damage <= 0) continue;
    const key = keyOf(hurt);
    const previous = events.get(key);
    if (previous === undefined || ('damage' in previous &&
      (hurt.headshot === previous.headshot ? hurt.damage > previous.damage : hurt.headshot))) events.set(key, hurt);
  }
  for (const death of replay.deathEvents) if (inRound(death)) events.set(keyOf(death), death);

  const vertices: BloodVertices = { position: [], uv: [], style: [], births: [], projection: [], normals: [], tangents: [] };
  const ranges: BloodDrawRange[] = [];
  const previousWallHits = new Map<string, { tick: number; position: Vector3 }>();
  for (const [key, event] of [...events].toSorted(([, a], [, b]) => a.tick - b.tick)) {
    const impact = bloodImpact(replay, start, event);
    if (impact === null) continue;
    const { position, direction, feet } = impact;
    const birth = (event.tick - start) / replay.tickRate;
    const lethal = 'weapon_item' in event;
    const count = lethal ? (event.headshot ? 3 : 2) + (seedOf(key) >= 0.5 ? 1 : 0)
      : event.headshot || event.damage >= 35 ? 2 : 1;
    const coneRight = new Vector3().crossVectors(direction, new Vector3(0, 0, 1));
    if (coneRight.lengthSq() < 0.001) coneRight.set(1, 0, 0);
    coneRight.normalize();
    const coneUp = new Vector3().crossVectors(coneRight, direction).normalize();
    const shoot = (ray: Vector3) => surface.trace(position.toArray(),
      position.clone().addScaledVector(ray, BLOOD_TRACE_DISTANCE).toArray());
    const rays = Array.from({ length: count }, (_, index) => {
      const angle = (seedOf(`${key}:azimuth`) + index / count) * TAU;
      const spread = Math.tan((4 + 6 * seedOf(`${key}:spread:${index}`)) * Math.PI / 180);
      return index === 0 ? direction : direction.clone()
        .addScaledVector(coneRight, Math.cos(angle) * spread).addScaledVector(coneUp, Math.sin(angle) * spread).normalize();
    });
    const hits = direction.lengthSq() === 0 ? [] : rays.map(shoot);
    const wall = hits.find((hit): hit is WorldSurfaceContact => hit !== null && Math.abs(hit.normal[2]) < 0.55);
    const floor = wall === undefined
      ? hits.find((hit) => hit !== null && hit.normal[2] >= 0.55)
        ?? surface.ground(feet, Math.max(0, BLOOD_TRACE_DISTANCE - Math.abs(position.z - feet[2])))
      : null;
    const firstVertex = vertices.position.length;
    const wallCentre = wall === undefined ? null : new Vector3(...wall.position);
    const previous = previousWallHits.get(event.victim_player_id);
    const repeated = wallCentre !== null && previous !== undefined &&
      event.tick - previous.tick <= BLOOD_BURST_SECONDS * replay.tickRate &&
      wallCentre.distanceToSquared(previous.position) <= 64 ** 2;
    if (wallCentre !== null) previousWallHits.set(event.victim_player_id, { tick: event.tick, position: wallCentre });
    const arterial = wall !== undefined && (lethal || event.headshot || event.damage >= 35 || repeated);
    for (let index = 0; index < count; index += 1) {
      const variation = `${key}:${index}`;
      const seed = seedOf(variation);
      const hit = hits[index];
      const receive = hit != null && Math.abs(hit.normal[2]) < 0.55 ? hit : wall ?? floor;
      if (receive == null) continue;
      const centre = new Vector3(...receive.position);
      const travel = smoothstep(24, 100, centre.distanceTo(position));
      const size = lethal ? 36 + 28 * (0.25 * seed + 0.75 * travel)
        : 20 + 16 * clamp01(event.damage / 65) * seed + (arterial ? 14 : 0);
      if (index > 0 && receive !== hit) {
        const normal = new Vector3(...receive.normal);
        const offset = rays[index]!.clone().sub(direction).projectOnPlane(normal);
        if (offset.lengthSq() === 0) offset.set(Math.cos(seed * TAU), Math.sin(seed * TAU), 0).projectOnPlane(normal);
        centre.addScaledVector(offset.normalize(), size * 0.22);
      }
      // The native sprite's streaks fan toward its top edge. Align the longest axis with the shot on the receiver.
      const onFloor = floor !== null;
      const angle = (seed - 0.5) * (index === 0 ? 0.8 : 2) - Math.PI / 2;
      const opacity = lethal ? (index === 0 ? 0.96 : 0.42 + 0.52 * travel) : 0.76;
      const spraySize = arterial ? size * (1 + (index === 0 ? 0.12 : 0.06) * travel) : size;
      appendBloodDecal(vertices, surface, { ...receive, position: centre.toArray() },
        spraySize * (onFloor ? 0.62 : 0.82), spraySize * (onFloor ? 0.76 : 1), direction, angle,
        seedOf(`${variation}:mirror`) >= 0.5, opacity, arterial ? 0.55 : 0, birth);
      if (!arterial) continue;
      // Overprint the native tile at different angles to join the streaks and
      // droplets around each long-range receiver. Near head hits also leave a
      // softer imprint toward the victim's projection onto the same wall.
      const turn = (seed - 0.5) * 1.3;
      if (index === 0 || travel > 0.35) {
        appendBloodDecal(vertices, surface, { ...receive, position: centre.toArray() }, size * 0.92, size * 0.95,
          direction, angle + Math.PI + turn, true, 0.48 + 0.48 * travel, 1, birth);
      }
      if (index !== 0 || !(lethal || repeated)) continue;
      if (event.headshot && travel < 0.35) {
        const normal = new Vector3(...receive.normal);
        const onWall = position.clone().sub(centre).projectOnPlane(normal);
        centre.addScaledVector(onWall, 0.72);
      }
      appendBloodDecal(vertices, surface, { ...receive, position: centre.toArray() }, size * 0.89, size * 0.90,
        direction, angle - Math.PI * 0.5 + turn, false, 0.56 + 0.31 * travel, 1, birth);
    }
    if (vertices.position.length > firstVertex) ranges.push({ tick: event.tick, vertexCount: vertices.position.length / 3 });
  }

  const geometry = new BufferGeometry()
    .setAttribute('position', new Float32BufferAttribute(vertices.position, 3))
    .setAttribute('uv', new Float32BufferAttribute(vertices.uv, 2))
    .setAttribute('decalStyle', new Float32BufferAttribute(vertices.style, 2))
    .setAttribute('bloodBirth', new Float32BufferAttribute(vertices.births, 1))
    .setAttribute('bloodProjection', new Float32BufferAttribute(vertices.projection, 4))
    .setAttribute('bloodNormal', new Float32BufferAttribute(vertices.normals, 3))
    .setAttribute('bloodTangent', new Float32BufferAttribute(vertices.tangents, 3));
  geometry.setDrawRange(0, 0);
  return { geometry, ranges };
}
