import {
  BackSide, Box3, BoxGeometry, BufferGeometry, CustomBlending, Data3DTexture, DataTexture, DstColorFactor,
  DynamicDrawUsage, Float32BufferAttribute, FloatType, Group, InstancedBufferAttribute, InstancedMesh, LinearFilter,
  Matrix4, Mesh, NearestFilter, OneFactor, PlaneGeometry, Ray, RedFormat, RGBAFormat, SrcColorFactor,
  UnsignedByteType, Vector3, Vector4, ZeroFactor, type Plane, type Texture,
} from 'three';
import {
  Break,
  Discard,
  Fn,
  If,
  Loop,
  abs,
  attribute,
  cameraPosition,
  clamp,
  cross,
  dot,
  float,
  floor,
  int,
  ivec2,
  length,
  mat3,
  max,
  min,
  mix,
  modelWorldMatrix,
  normalize,
  positionWorld,
  pow,
  screenUV,
  select,
  smoothstep,
  sqrt,
  texture,
  texture3D,
  textureLoad,
  textureSize,
  uniform,
  uv,
  varying,
  vec2,
  vec3,
  vec4,
} from 'three/tsl';
import { NodeMaterial, type Node, type TextureNode, type UniformNode } from 'three/webgpu';

import type { MapBatch, MapMaterial, MapScene } from '../../data/mapSceneBinary';
import type { NativeUtilitySpriteBundle } from '../../data/utilitySprites';
import type { ReplayBulletTrace, ReplayDeathEvent, ReplayFrameRecord, ReplayHurtEvent, ReplayPlayerRecord } from '../../shared/desktop/dto';
import { frameIndexAtTick, type ReplaySlice } from '../map/replayModel';
import { mapBatchBounds } from './mapBatchBounds';
import type { MapActorProbeUniforms } from './mapActorProbes';
import { effectLighting } from './mapAmbientEffects';
import { createTexture } from './mapSceneTextures';
import { solvePovEyeHeight } from './povOptics';
import type { Point3 } from './sceneMath';
import { tslClipPlaneDiscard, tslLinearToSrgb, tslOctahedralNormal } from './tslCommon';
import { clamp01, seedOf, smoothstep as cpuSmoothstep, TAU } from './utilityParticles';

const DECAL_SURFACE_MATERIAL = {
  concrete: 'concrete',
  wood: 'wood',
  metal: 'metal',
} as const;
type DecalSurfaceMaterial = (typeof DECAL_SURFACE_MATERIAL)[keyof typeof DECAL_SURFACE_MATERIAL];

export interface WorldSurfaceContact {
  readonly position: Point3;
  /** Source-space normal facing the exposed side of the receiver. */
  readonly normal: Point3;
  readonly material?: DecalSurfaceMaterial;
}

const DECAL_SURFACE_CONFIG = {
  groundProbeLift: 3,
  surfaceEpsilon: 0.005,
  bvhLeafLimit: 6,
  floorNormalZMin: 0.65,
  bulletTraceBefore: 4,
  bulletTraceAfter: 2,
  opaqueAlphaMode: 'opaque',
} as const;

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
  const before = Math.min(DECAL_SURFACE_CONFIG.bulletTraceBefore, length) / length;
  const after = DECAL_SURFACE_CONFIG.bulletTraceAfter / length;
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

const { groundProbeLift: GROUND_PROBE_LIFT, surfaceEpsilon: SURFACE_EPSILON } = DECAL_SURFACE_CONFIG;

function receiverNode(sections: ReceiverSection[]): ReceiverNode {
  const bounds = new Box3();
  for (const section of sections) bounds.union(section.bounds);
  if (sections.length <= DECAL_SURFACE_CONFIG.bvhLeafLimit) return { bounds, sections };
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
      if (batch.overlay || material.alpha !== DECAL_SURFACE_CONFIG.opaqueAlphaMode || material.water !== null || batch.indices.length === 0) continue;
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
        if (ground && this.normal.z < DECAL_SURFACE_CONFIG.floorNormalZMin) continue;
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

const DECAL_TILE = {
  scorch: 0,
  burn: 1,
  concrete: 2,
  wood: 3,
  metal: 4,
} as const;

const DECAL_TEXTURES = ['heScorch', 'molotovScorch', 'concreteDecal', 'woodDecal', 'metalDecal', 'bloodDecal'] as const;
type DecalTextureKey = typeof DECAL_TEXTURES[number];

const BULLET_MATERIALS = {
  [DECAL_SURFACE_MATERIAL.concrete]: DECAL_TILE.concrete,
  [DECAL_SURFACE_MATERIAL.wood]: DECAL_TILE.wood,
  [DECAL_SURFACE_MATERIAL.metal]: DECAL_TILE.metal,
} as const satisfies Record<DecalSurfaceMaterial, number>;

const DECAL_CONFIG = {
  heMaxFloorDrop: 36,
  infernoMaxFloorDrop: 20,
  infernoFadeSeconds: 34,
  infernoCellSize: 15,
  capacity: {
    bullet: 256,
    scorch: 64,
    burn: 384,
  },
  normalOffset: 0.14,
  burnProjectionDepth: 32,
  polygonOffsetFactor: -1,
  polygonOffsetUnits: -1,
  renderOrder: {
    scorch: -0.9,
    burn: -0.8,
    modulatedBullets: -0.71,
    bullet: -0.7,
    blood: -0.6,
  },
  modulateNeutralGrayScale: 255.0 / 128.0,
  alphaDiscardThreshold: 1.0 / 255.0,
  projectedScorch: {
    outerCutoffDeg: 60.0,
    innerCutoffDeg: 55.0,
  },
  infernoKinds: new Set<string>(['inferno', 'molotov', 'incendiary']),
  effectPhase: 'effect',
  bulletSize: {
    woodBaseWidth: 5.6,
    defaultBaseWidth: 3.5,
    widthJitter: 1.8,
    baseHeight: 3.1,
    heightJitter: 1.6,
    opacity: 0.88,
  },
  scorchSize: {
    baseWidth: 58,
    widthJitter: 18,
    baseHeight: 55,
    heightJitter: 15,
    opacity: 0.65,
  },
  burnSize: {
    baseWidth: 37,
    widthJitter: 14,
    baseHeight: 38,
    heightJitter: 12,
    opacity: 0.36,
  },
} as const;

const DECAL_POM_CONFIG = {
  steps: 6,
  tileSizePx: 256.0,
  halfTexel: 0.5 / 256.0,
  minStrength: 0.001,
  fadeNearDistance: 160.0,
  fadeFarDistance: 420.0,
  viewDistEpsilon: 1e-4,
  minViewZ: 0.25,
  depthScale: 0.085,
  craterInnerRadius: 0.08,
  craterOuterRadius: 0.72,
  denomEpsilon: 1e-5,
  selfShadowMin: 0.72,
} as const;

const BLOOD_DECAL_CONFIG = {
  tileSizePx: 512.0,
  halfTexel: 0.5 / 512.0,
  atlasNormalWidth: 1024,
  atlasNormalHeight: 512,
  traceDistance: 168,
  receiverDepth: 1,
  burstSeconds: 0.45,
  burstRadiusSq: 64 ** 2,
  maxPlayerHistorySeconds: 0.3,
  eyeMatchRadiusSq: 24 ** 2,
  impactMatchRadiusSq: 22 ** 2,
  traceOvershoot: 12,
  wallNormalZThreshold: 0.55,
  triangleNormalDotMin: 0.94,
  highDamageThreshold: 35,
  dryingAgeSeconds: 10.0,
  facingDivisor: 10.0,
  fallbackNormal: [128.0 / 255.0, 128.0 / 255.0, 0.15] as const,
  driedRoughness: 0.6,
  ambientFloor: 0.1,
  specularScale: 0.04 * 0.2,
  hitgroup: {
    headId: 1,
    stomachId: 3,
    leftLegId: 6,
    rightLegId: 7,
    neckId: 8,
  },
} as const;

const { scorch: SCORCH, burn: BURN, concrete: CONCRETE, wood: WOOD, metal: METAL } = DECAL_TILE;
const { normalOffset: NORMAL_OFFSET } = DECAL_CONFIG;
const { steps: BULLET_POM_STEPS, halfTexel: BULLET_POM_HALF_TEXEL } = DECAL_POM_CONFIG;
const BLOOD_TILE_HALF_TEXEL = BLOOD_DECAL_CONFIG.halfTexel;

export const projectedScorchByScene = new WeakMap<object, InstancedMesh>();

interface DecalPlaceholders {
  readonly sprite: DataTexture;
  readonly depth: DataTexture;
  readonly floatRGBA: DataTexture;
  readonly volumeRGBA: Data3DTexture;
  readonly volumeRed: Data3DTexture;
}

function createDecalPlaceholders(): DecalPlaceholders {
  const sprite = new DataTexture(new Uint8Array([128, 128, 128, 0]), 1, 1, RGBAFormat, UnsignedByteType);
  sprite.minFilter = sprite.magFilter = LinearFilter;
  sprite.needsUpdate = true;

  const depth = new DataTexture(new Float32Array([1]), 1, 1, RedFormat, FloatType);
  depth.minFilter = depth.magFilter = NearestFilter;
  depth.needsUpdate = true;

  const floatRGBA = new DataTexture(new Float32Array(24), 6, 1, RGBAFormat, FloatType);
  floatRGBA.minFilter = floatRGBA.magFilter = NearestFilter;
  floatRGBA.needsUpdate = true;

  const volumeRGBA = new Data3DTexture(new Uint8Array([128, 128, 128, 255]), 1, 1, 1);
  volumeRGBA.format = RGBAFormat;
  volumeRGBA.type = UnsignedByteType;
  volumeRGBA.minFilter = volumeRGBA.magFilter = LinearFilter;
  volumeRGBA.needsUpdate = true;

  const volumeRed = new Data3DTexture(new Uint8Array([255]), 1, 1, 1);
  volumeRed.format = RedFormat;
  volumeRed.type = UnsignedByteType;
  volumeRed.minFilter = volumeRed.magFilter = LinearFilter;
  volumeRed.needsUpdate = true;

  return { sprite, depth, floatRGBA, volumeRGBA, volumeRed };
}

function disposeDecalPlaceholders(p: DecalPlaceholders): void {
  p.sprite.dispose();
  p.depth.dispose();
  p.floatRGBA.dispose();
  p.volumeRGBA.dispose();
  p.volumeRed.dispose();
}

interface DecalSharedUniforms {
  readonly hasDecals: UniformNode<'float', number>;
  readonly clipPlane: UniformNode<'vec4', Vector4>;
  readonly decalPomStrength: UniformNode<'float', number>;
  readonly textures: Record<DecalTextureKey, TextureNode>;
}

interface BloodDecalUniforms {
  readonly decalTime: UniformNode<'float', number>;
  readonly sunDirection: UniformNode<'vec3', Vector3>;
  readonly sunColor: UniformNode<'vec3', Vector3>;
  readonly bloodNormalAtlas: TextureNode;
  readonly hasBloodNormal: UniformNode<'float', number>;
  readonly actorProbes: ReturnType<typeof texture3D>;
  readonly probeOrigin: UniformNode<'vec3', Vector3>;
  readonly probeInvSize: UniformNode<'vec3', Vector3>;
  readonly probeHalfTexel: UniformNode<'vec3', Vector3>;
  readonly hasActorProbes: UniformNode<'float', number>;
  readonly actorProbeCube: ReturnType<typeof texture3D>;
  readonly actorProbeSun: ReturnType<typeof texture3D>;
  readonly actorProbeBoxes: TextureNode;
  readonly actorProbeFaceSize: UniformNode<'vec3', Vector3>;
  readonly actorProbeBoxCount: UniformNode<'int', number>;
}

interface ProjectedScorchUniforms {
  readonly projectionDepth: TextureNode;
  readonly hasProjectionDepth: UniformNode<'float', number>;
  readonly inverseViewProjection: UniformNode<'mat4', Matrix4>;
}

function syncBloodProbeUniforms(target: BloodDecalUniforms, source: MapActorProbeUniforms, placeholders: DecalPlaceholders): void {
  target.actorProbes.value = source.actorProbes.value ?? placeholders.volumeRGBA;
  target.probeOrigin.value.copy(source.probeOrigin.value);
  target.probeInvSize.value.copy(source.probeInvSize.value);
  target.probeHalfTexel.value.copy(source.probeHalfTexel.value);
  target.hasActorProbes.value = source.hasActorProbes.value && source.actorProbes.value !== null ? 1 : 0;
  target.actorProbeCube.value = source.actorProbeCube.value ?? placeholders.volumeRGBA;
  target.actorProbeSun.value = source.actorProbeSun.value ?? placeholders.volumeRed;
  target.actorProbeBoxes.value = source.actorProbeBoxes.value ?? placeholders.floatRGBA;
  target.actorProbeFaceSize.value.copy(source.actorProbeFaceSize.value);
  target.actorProbeBoxCount.value = source.actorProbeCube.value !== null ? source.actorProbeBoxCount.value : 0;
}

function evaluateBloodDirectionalProbe(
  worldPos: Node<'vec3'>,
  worldNormal: Node<'vec3'>,
  u: BloodDecalUniforms,
): Node<'vec4'> {
  const lighting = vec4(0.5, 0.5, 0.5, 1.0).toVar();
  If(u.actorProbeBoxCount.greaterThan(int(0)), () => {
    const p = vec4(worldPos.x, worldPos.z.negate(), worldPos.y, 1.0);
    const selected = int(0).toVar();
    const bestUv = vec3(0.0).toVar();
    const nearest = float(1e30).toVar();
    Loop({ start: int(0), end: u.actorProbeBoxCount, type: 'int', condition: '<' }, ({ i }) => {
      const b0 = textureLoad(u.actorProbeBoxes, ivec2(int(0), i), int(0));
      const b1 = textureLoad(u.actorProbeBoxes, ivec2(int(1), i), int(0));
      const b2 = textureLoad(u.actorProbeBoxes, ivec2(int(2), i), int(0));
      const q = vec3(dot(p, b0), dot(p, b1), dot(p, b2));
      const outside = q.sub(clamp(q, 0.0, 1.0));
      const isInside = outside.x.equal(0.0).and(outside.y.equal(0.0)).and(outside.z.equal(0.0));
      If(isInside, () => {
        selected.assign(i);
        bestUv.assign(q);
        Break();
      });
      const b3 = textureLoad(u.actorProbeBoxes, ivec2(int(3), i), int(0)).xyz;
      const scaled = outside.mul(b3);
      const distSq = dot(scaled, scaled);
      If(distSq.lessThan(nearest), () => {
        nearest.assign(distSq);
        selected.assign(i);
        bestUv.assign(q);
      });
    });
    const size = textureLoad(u.actorProbeBoxes, ivec2(int(5), selected), int(0)).xyz;
    const base = textureLoad(u.actorProbeBoxes, ivec2(int(4), selected), int(0)).xyz;
    const texel = base.add(clamp(bestUv.mul(size), vec3(0.5), size.sub(0.5)));
    const n = vec3(worldNormal.x, worldNormal.z.negate(), worldNormal.y);
    const negX = select(n.x.lessThan(0.0), u.actorProbeFaceSize.y, float(0.0));
    const negY = select(n.y.lessThan(0.0), u.actorProbeFaceSize.y, float(0.0));
    const negZ = select(n.z.lessThan(0.0), u.actorProbeFaceSize.y, float(0.0));
    const invSize = vec3(1.0).div(u.actorProbeFaceSize.mul(vec3(3.0, 2.0, 1.0)));
    const cx = u.actorProbeCube.sample(texel.add(vec3(0.0, negX, 0.0)).mul(invSize)).level(float(0)).rgb;
    const cy = u.actorProbeCube.sample(texel.add(vec3(u.actorProbeFaceSize.x, negY, 0.0)).mul(invSize)).level(float(0)).rgb;
    const cz = u.actorProbeCube.sample(texel.add(vec3(u.actorProbeFaceSize.x.mul(2.0), negZ, 0.0)).mul(invSize)).level(float(0)).rgb;
    const sun = u.actorProbeSun.sample(texel.div(u.actorProbeFaceSize)).level(float(0)).r;
    lighting.assign(vec4(cx.mul(n.x.mul(n.x)).add(cy.mul(n.y.mul(n.y))).add(cz.mul(n.z.mul(n.z))), sun));
  }).ElseIf(u.hasActorProbes.greaterThan(0.5), () => {
    const source = vec3(worldPos.x, worldPos.z.negate(), worldPos.y);
    const probe = u.actorProbes.sample(source.sub(u.probeOrigin).mul(u.probeInvSize).add(u.probeHalfTexel)).level(float(0));
    lighting.assign(vec4(probe.rgb.mul(probe.rgb).mul(4.0), probe.a));
  });
  return lighting;
}

/**
 * 6-step radial crater Parallax Occlusion Mapping in bullet-hole decal tangent
 * space (`projectorX`, `projectorY`, `projectorZ` + camera view ray), with
 * distance fade, interior self-shadowing (`0.72..1.0`), and half-texel atlas
 * tile clamping.
 */
export function tslBulletCraterPom(
  baseUv: Node<'vec2'>,
  worldPos: Node<'vec3'>,
  projectorX: Node<'vec3'>,
  projectorY: Node<'vec3'>,
  projectorZ: Node<'vec3'>,
  pomStrength: UniformNode<'float', number>,
): { readonly uv: Node<'vec2'>; readonly selfShadow: Node<'float'> } {
  const pom = DECAL_POM_CONFIG;
  const outUv = baseUv.toVar();
  const selfShadow = float(1.0).toVar();

  If(pomStrength.greaterThan(pom.minStrength), () => {
    const viewVec = cameraPosition.sub(worldPos);
    const viewDist = length(viewVec);
    const distanceFade = float(1.0).sub(smoothstep(pom.fadeNearDistance, pom.fadeFarDistance, viewDist));
    const strength = clamp(pomStrength, 0.0, 1.0).mul(distanceFade);

    If(strength.greaterThan(pom.minStrength), () => {
      const viewDir = viewVec.div(max(viewDist, float(pom.viewDistEpsilon)));
      const axisT = normalize(projectorX);
      const axisB = normalize(projectorY).negate();
      const axisN = normalize(projectorZ);
      const viewZ = max(abs(dot(viewDir, axisN)), float(pom.minViewZ));
      const viewTangent = vec2(dot(viewDir, axisT), dot(viewDir, axisB));
      const maxOffset = viewTangent.div(viewZ).mul(strength.mul(pom.depthScale));
      const stepUv = maxOffset.div(float(BULLET_POM_STEPS));
      const stepDepth = float(1.0 / BULLET_POM_STEPS);

      const curUv = baseUv.toVar();
      const prevUv = baseUv.toVar();
      const curLayer = float(0.0).toVar();
      const prevDiff = float(0.0).toVar();
      const hitDepth = float(0.0).toVar();

      Loop({ start: int(0), end: int(BULLET_POM_STEPS), type: 'int', condition: '<' }, () => {
        const radial = length(curUv.sub(0.5).mul(2.0));
        const craterDepth = float(1.0).sub(smoothstep(pom.craterInnerRadius, pom.craterOuterRadius, radial));
        const diff = curLayer.sub(craterDepth);
        If(diff.greaterThanEqual(0.0), () => {
          const denom = max(diff.sub(prevDiff), float(pom.denomEpsilon));
          const weight = clamp(diff.div(denom), 0.0, 1.0);
          outUv.assign(mix(curUv, prevUv, weight));
          hitDepth.assign(clamp(craterDepth, 0.0, 1.0));
          Break();
        });
        prevUv.assign(curUv);
        prevDiff.assign(diff);
        curUv.subAssign(stepUv);
        curLayer.addAssign(stepDepth);
        hitDepth.assign(clamp(craterDepth, 0.0, 1.0));
      });

      outUv.assign(clamp(outUv, vec2(BULLET_POM_HALF_TEXEL), vec2(1.0 - BULLET_POM_HALF_TEXEL)));
      selfShadow.assign(mix(float(1.0), float(pom.selfShadowMin), hitDepth.mul(strength)));
    });
  });

  return { uv: outUv, selfShadow };
}

function applyCutawayClip(clipPlane: UniformNode<'vec4', Vector4>, enableClip: boolean): void {
  if (enableClip) {
    tslClipPlaneDiscard(positionWorld, clipPlane);
  }
}

function createSurfaceDecalMaterial(
  shared: DecalSharedUniforms,
  options: { readonly modulated: boolean; readonly bulletPom: boolean; readonly clipping: boolean },
): NodeMaterial {
  const material = new NodeMaterial();
  material.transparent = true;
  material.depthWrite = false;
  material.toneMapped = false;
  material.polygonOffset = true;
  material.polygonOffsetFactor = DECAL_CONFIG.polygonOffsetFactor;
  material.polygonOffsetUnits = DECAL_CONFIG.polygonOffsetUnits;
  if (options.modulated) {
    material.blending = CustomBlending;
    material.blendSrc = DstColorFactor;
    material.blendDst = ZeroFactor;
    material.blendSrcAlpha = ZeroFactor;
    material.blendDstAlpha = OneFactor;
  }

  const vStyle = varying(attribute('decalStyle', 'vec2'), 'vDecalStyle');
  const vProjX = options.bulletPom
    ? varying(modelWorldMatrix.mul(vec4(attribute('projectorX', 'vec3'), 0.0)).xyz, 'vBulletProjX')
    : null;
  const vProjY = options.bulletPom
    ? varying(modelWorldMatrix.mul(vec4(attribute('projectorY', 'vec3'), 0.0)).xyz, 'vBulletProjY')
    : null;
  const vProjZ = options.bulletPom
    ? varying(modelWorldMatrix.mul(vec4(attribute('projectorZ', 'vec3'), 0.0)).xyz, 'vBulletProjZ')
    : null;

  material.outputNode = Fn(() => {
    applyCutawayClip(shared.clipPlane, options.clipping);
    If(shared.hasDecals.lessThan(0.5), () => {
      Discard();
    });

    const baseUv = vec2(uv().x, float(1.0).sub(uv().y));
    const tile = floor(vStyle.y.add(0.5));
    const isModulated = tile.equal(CONCRETE).or(tile.equal(WOOD));
    if (options.modulated) {
      If(isModulated.not(), () => { Discard(); });
    } else {
      If(isModulated, () => { Discard(); });
    }

    const sampleUv = baseUv.toVar();
    const pomShadow = float(1.0).toVar();
    if (options.bulletPom && vProjX && vProjY && vProjZ) {
      If(tile.greaterThanEqual(CONCRETE), () => {
        const pom = tslBulletCraterPom(baseUv, positionWorld, vProjX, vProjY, vProjZ, shared.decalPomStrength);
        sampleUv.assign(pom.uv);
        pomShadow.assign(pom.selfShadow);
      });
    }

    const ink = vec4(0.0).toVar();
    If(tile.equal(SCORCH), () => { ink.assign(shared.textures.heScorch.sample(sampleUv)); });
    If(tile.equal(BURN), () => { ink.assign(shared.textures.molotovScorch.sample(sampleUv)); });
    If(tile.equal(CONCRETE), () => { ink.assign(shared.textures.concreteDecal.sample(sampleUv)); });
    If(tile.equal(WOOD), () => { ink.assign(shared.textures.woodDecal.sample(sampleUv)); });
    If(tile.equal(METAL), () => { ink.assign(shared.textures.metalDecal.sample(sampleUv)); });

    if (options.modulated) {
      // Concrete and wood csgo_decalmodulate materials author neutral gray at byte 128.
      const modulatedRgb = mix(vec3(1.0), ink.rgb.mul(DECAL_CONFIG.modulateNeutralGrayScale).mul(pomShadow), vStyle.x);
      return vec4(modulatedRgb, 1.0);
    }
    const litRgb = ink.rgb.mul(pomShadow);
    return vec4(tslLinearToSrgb(litRgb), ink.a.mul(vStyle.x));
  })();

  return material;
}

function createProjectedScorchMaterial(shared: DecalSharedUniforms, proj: ProjectedScorchUniforms): NodeMaterial {
  const material = new NodeMaterial();
  material.transparent = true;
  material.depthWrite = false;
  material.depthTest = false;
  material.toneMapped = false;
  material.side = BackSide;
  material.blending = CustomBlending;
  material.blendSrc = DstColorFactor;
  material.blendDst = SrcColorFactor;
  material.blendSrcAlpha = ZeroFactor;
  material.blendDstAlpha = OneFactor;

  const vStyle = varying(attribute('decalStyle', 'vec2'), 'vBurnStyle');
  const vProjX = varying(modelWorldMatrix.mul(vec4(attribute('projectorX', 'vec3'), 0.0)).xyz, 'vBurnProjX');
  const vProjY = varying(modelWorldMatrix.mul(vec4(attribute('projectorY', 'vec3'), 0.0)).xyz, 'vBurnProjY');
  const vProjZ = varying(modelWorldMatrix.mul(vec4(attribute('projectorZ', 'vec3'), 0.0)).xyz, 'vBurnProjZ');
  const vProjOrigin = varying(modelWorldMatrix.mul(vec4(attribute('projectorOrigin', 'vec3'), 1.0)).xyz, 'vBurnProjOrigin');

  const reconstructReceiver = (uvCoord: Node<'vec2'>): Node<'vec3'> => {
    const depth = proj.projectionDepth.sample(uvCoord).r;
    const ndc = vec2(uvCoord.x.mul(2.0).sub(1.0), float(1.0).sub(uvCoord.y.mul(2.0)));
    const world = proj.inverseViewProjection.mul(vec4(ndc.x, ndc.y, depth, 1.0));
    return world.xyz.div(world.w);
  };

  material.outputNode = Fn(() => {
    If(shared.hasDecals.lessThan(0.5).or(proj.hasProjectionDepth.lessThan(0.5)), () => {
      Discard();
    });
    const screen = screenUV;
    const receiver = reconstructReceiver(screen);
    const delta = receiver.sub(vProjOrigin);
    const local = vec3(
      dot(delta, vProjX).div(max(dot(vProjX, vProjX), float(1e-6))),
      dot(delta, vProjY).negate().div(max(dot(vProjY, vProjY), float(1e-6))),
      dot(delta, vProjZ).div(max(dot(vProjZ, vProjZ), float(1e-6))),
    ).add(0.5);
    If(
      local.x.lessThan(0.0).or(local.y.lessThan(0.0)).or(local.z.lessThan(0.0))
        .or(local.x.greaterThan(1.0)).or(local.y.greaterThan(1.0)).or(local.z.greaterThan(1.0)),
      () => {
        Discard();
      },
    );

    const depthSize = textureSize(proj.projectionDepth, int(0)) as unknown as Node<'ivec2'>;
    const stepUv = vec2(1.0).div(depthSize.toVec2());
    const left = receiver.sub(reconstructReceiver(screen.sub(vec2(stepUv.x, 0.0))));
    const right = reconstructReceiver(screen.add(vec2(stepUv.x, 0.0))).sub(receiver);
    const down = receiver.sub(reconstructReceiver(screen.sub(vec2(0.0, stepUv.y))));
    const up = reconstructReceiver(screen.add(vec2(0.0, stepUv.y))).sub(receiver);
    const dx = select(abs(left.y).lessThan(abs(right.y)), left, right);
    const dy = select(abs(down.y).lessThan(abs(up.y)), down, up);
    const cutoffBias = Math.cos((DECAL_CONFIG.projectedScorch.outerCutoffDeg * Math.PI) / 180.0);
    const cutoffScale = 1.0 / (Math.cos((DECAL_CONFIG.projectedScorch.innerCutoffDeg * Math.PI) / 180.0) - cutoffBias);
    const gain = dot(normalize(cross(dx, dy)), normalize(vProjZ)).sub(cutoffBias).mul(cutoffScale);
    const texel = shared.textures.molotovScorch.sample(local.xy);
    const alpha = vStyle.x.mul(texel.a).mul(min(gain, float(1.0)));
    If(alpha.lessThan(DECAL_CONFIG.alphaDiscardThreshold), () => {
      Discard();
    });
    return vec4(mix(vec3(0.5), texel.rgb, alpha), 1.0);
  })();

  return material;
}

function createBloodDecalMaterial(
  shared: DecalSharedUniforms,
  blood: BloodDecalUniforms,
  clipping: boolean,
): NodeMaterial {
  const material = new NodeMaterial();
  material.transparent = true;
  material.depthWrite = false;
  material.toneMapped = false;
  material.polygonOffset = true;
  material.polygonOffsetFactor = DECAL_CONFIG.polygonOffsetFactor;
  material.polygonOffsetUnits = DECAL_CONFIG.polygonOffsetUnits;

  const vStyle = varying(attribute('decalStyle', 'vec2'), 'vBloodStyle');
  const vBirth = varying(attribute('bloodBirth', 'float'), 'vBloodBirth');
  const vProjection = varying(attribute('bloodProjection', 'vec4'), 'vBloodProjection');
  const vNormal = varying(attribute('bloodNormal', 'vec3'), 'vBloodNormal');
  const vTangent = varying(attribute('bloodTangent', 'vec3'), 'vBloodTangent');

  const bloodTileUv = (uvCoord: Node<'vec2'>, tile: number): Node<'vec2'> => {
    const p = clamp(uvCoord, vec2(BLOOD_TILE_HALF_TEXEL), vec2(1.0 - BLOOD_TILE_HALF_TEXEL));
    return vec2(p.x.add(tile).mul(0.5), p.y);
  };

  material.outputNode = Fn(() => {
    applyCutawayClip(shared.clipPlane, clipping);
    If(shared.hasDecals.lessThan(0.5), () => {
      Discard();
    });

    const baseUv = vec2(uv().x, float(1.0).sub(uv().y));
    const age = max(float(0.0), blood.decalTime.sub(vBirth));
    const localX = select(vProjection.w.lessThan(0.0), float(1.0).sub(baseUv.x), baseUv.x);
    const local = vec3(localX, baseUv.y, vProjection.z);
    const colorUv = select(blood.hasBloodNormal.greaterThan(0.5), bloodTileUv(baseUv, 0.0), baseUv);
    const ink = shared.textures.bloodDecal.sample(colorUv);
    const bc = BLOOD_DECAL_CONFIG;
    const facing = dot(normalize(vNormal), cameraPosition.sub(positionWorld)).div(bc.facingDivisor);
    If(facing.lessThan(0.0), () => { Discard(); });
    const alpha = ink.a.mul(min(facing, float(1.0)));
    If(alpha.lessThan(DECAL_CONFIG.alphaDiscardThreshold), () => { Discard(); });

    const aging = age.lessThan(bc.dryingAgeSeconds).or(vStyle.x.lessThan(0.98));
    const weight = clamp(ink.r.mul(alpha), 0.0, 1.0).mul(float(1.0).sub(length(local.sub(0.5))));
    const ageTerm = select(aging, clamp(sqrt(age.mul(0.1)), 0.0, 1.0).sub(0.5), float(1.0));
    const shift = weight.mul(ageTerm).mul(-60.0);
    const agedLocal = local.add(vec3(vProjection.x, vProjection.y, 0.0).mul(shift)).sub(0.5)
      .mul(float(1.0).add(shift.mul(0.02))).add(0.5);
    const normalUvX = select(vProjection.w.lessThan(0.0), float(1.0).sub(agedLocal.x), agedLocal.x);
    const normalUv = vec2(normalUvX, agedLocal.y);
    const sampledNormal = blood.bloodNormalAtlas.sample(bloodTileUv(normalUv, 1.0)).rgb;
    const authoredNormal = select(
      blood.hasBloodNormal.greaterThan(0.5),
      sampledNormal,
      vec3(...bc.fallbackNormal),
    );

    const coverage = pow(clamp(alpha.sub(0.86).mul(6.25), 0.0, 1.0), float(2.0)).toVar();
    const dried = float(1.0).toVar();
    If(aging, () => {
      const spread = clamp(
        age.mul(25.0 / 3.0)
          .add(pow(alpha, float(0.2)).sub(1.0).mul(24.0))
          .sub(length(vec2(0.5).sub(agedLocal.xy)).mul(2.0)),
        0.0,
        1.0,
      );
      const dryVal = smoothstep(0.0, 1.0, clamp(age.sub(2.0).mul(0.125).sub(alpha).add(1.0), 0.0, 1.0))
        .mul(float(1.0).add(float(1.0).sub(vStyle.x).mul(0.2)));
      dried.assign(dryVal);
      const wet = mix(clamp(alpha.sub(1.0).add(spread).div(spread.add(0.01)), 0.0, 1.0), alpha, spread);
      const covBase = clamp(wet.sub(clamp(dryVal.mul(0.86), 0.0, 1.0)).div(float(1.01).sub(clamp(dryVal.mul(0.85), 0.0, 1.0))), 0.0, 1.0);
      coverage.assign(pow(covBase, float(2.0)));
    });

    const normalTS = tslOctahedralNormal(authoredNormal.rg);
    const projectorZ = normalize(vNormal);
    const projectorX = normalize(vTangent);
    const projectorY = normalize(cross(projectorZ, projectorX));
    const mappedNormal = mat3(projectorX, projectorY, projectorZ).mul(normalTS);
    const n = mix(projectorZ, mappedNormal, clamp(coverage.sub(0.75).mul(4.0), 0.0, 1.0));
    const roughness = mix(authoredNormal.b, float(bc.driedRoughness), dried);
    const probe = evaluateBloodDirectionalProbe(positionWorld, n, blood);
    const nl = max(dot(n, blood.sunDirection), float(0.0));
    const direct = blood.sunColor.mul(nl.mul(probe.a));
    const specular = vec3(0.0).toVar();
    If(nl.greaterThan(0.0), () => {
      const h = normalize(blood.sunDirection.add(normalize(cameraPosition.sub(positionWorld).sub(mappedNormal))));
      const nh = dot(n, h);
      const lh = max(float(0.0), dot(blood.sunDirection, h));
      const r2 = roughness.mul(roughness);
      const r4 = r2.mul(r2);
      const d = nh.mul(nh).mul(r4.sub(1.0)).add(1.0);
      const denom = max(float(1e-6), d.mul(d).mul(lh).mul(lh).mul(roughness.mul(4.0).add(2.0)));
      specular.assign(direct.mul(r4.mul(bc.specularScale).div(denom)));
    });
    const lit = ink.rgb.mul(probe.rgb.add(direct).add(vec3(bc.ambientFloor))).add(specular);
    return vec4(tslLinearToSrgb(lit), coverage);
  })();

  return material;
}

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
    normal.clone().multiplyScalar(tile === BURN ? DECAL_CONFIG.burnProjectionDepth : 1))
    .setPosition(x + NORMAL_OFFSET * normal.x, z + NORMAL_OFFSET * normal.y, -y + NORMAL_OFFSET * normal.z);
  return { tick, matrix, opacity, tile };
}

class DecalBatch {
  private readonly style: InstancedBufferAttribute;
  private readonly projectorX: InstancedBufferAttribute;
  private readonly projectorY: InstancedBufferAttribute;
  private readonly projectorZ: InstancedBufferAttribute;
  private readonly projectorOrigin: InstancedBufferAttribute;
  readonly mesh: InstancedMesh<BufferGeometry, NodeMaterial>;
  private end = -1;

  constructor(material: NodeMaterial, private readonly capacity: number, order: number, projected = false) {
    this.style = new InstancedBufferAttribute(new Float32Array(capacity * 2), 2).setUsage(DynamicDrawUsage);
    this.projectorX = new InstancedBufferAttribute(new Float32Array(capacity * 3), 3).setUsage(DynamicDrawUsage);
    this.projectorY = new InstancedBufferAttribute(new Float32Array(capacity * 3), 3).setUsage(DynamicDrawUsage);
    this.projectorZ = new InstancedBufferAttribute(new Float32Array(capacity * 3), 3).setUsage(DynamicDrawUsage);
    this.projectorOrigin = new InstancedBufferAttribute(new Float32Array(capacity * 3), 3).setUsage(DynamicDrawUsage);
    const geometry = (projected ? new BoxGeometry() : new PlaneGeometry(1, 1))
      .setAttribute('decalStyle', this.style)
      .setAttribute('projectorX', this.projectorX)
      .setAttribute('projectorY', this.projectorY)
      .setAttribute('projectorZ', this.projectorZ)
      .setAttribute('projectorOrigin', this.projectorOrigin);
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
        this.write(--next, patch, 1 - cpuSmoothstep(0, fadeTicks, tick - patch.extinguishedTick));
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
    const e = mark.matrix.elements;
    this.projectorX.setXYZ(index, e[0], e[1], e[2]);
    this.projectorY.setXYZ(index, e[4], e[5], e[6]);
    this.projectorZ.setXYZ(index, e[8], e[9], e[10]);
    this.projectorOrigin.setXYZ(index, e[12], e[13], e[14]);
  }

  private publish(count: number): void {
    this.mesh.count = count;
    this.mesh.visible = count > 0;
    if (count > 0) {
      this.mesh.instanceMatrix.needsUpdate = true;
      this.style.needsUpdate = true;
      this.projectorX.needsUpdate = true;
      this.projectorY.needsUpdate = true;
      this.projectorZ.needsUpdate = true;
      this.projectorOrigin.needsUpdate = true;
    }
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
  private readonly placeholders = createDecalPlaceholders();
  private readonly textureSlots: Record<DecalTextureKey, Texture | null> = {
    heScorch: null,
    molotovScorch: null,
    concreteDecal: null,
    woodDecal: null,
    metalDecal: null,
    bloodDecal: null,
  };
  private readonly shared: DecalSharedUniforms;
  private readonly projectedUniforms: ProjectedScorchUniforms;
  private readonly bloodUniforms: BloodDecalUniforms;
  private sprites: NativeUtilitySpriteBundle | null = null;
  private readonly scorchMaterial: NodeMaterial;
  private readonly bulletMaterial: NodeMaterial;
  private readonly modulatedMaterial: NodeMaterial;
  private readonly burnMaterial: NodeMaterial;
  private readonly scorch: DecalBatch;
  private readonly burn: DecalBatch;
  private readonly bullet: DecalBatch;
  private readonly modulatedBullets: InstancedMesh<BufferGeometry, NodeMaterial>;
  private readonly blood: Mesh<BufferGeometry, NodeMaterial>;
  private readonly clippingPlanes: Plane[] | null;
  private round: RoundMarks | null = null;
  private renderedTick = NaN;
  private scene: object | null = null;
  private bloodNormalTexture: Texture | null = null;

  constructor(clippingPlanes: Plane[] | null = null) {
    this.clippingPlanes = clippingPlanes;
    this.shared = {
      hasDecals: uniform(0),
      clipPlane: uniform(new Vector4(0, 0, 0, 1)),
      decalPomStrength: uniform(1.0),
      textures: {
        heScorch: texture(this.placeholders.sprite),
        molotovScorch: texture(this.placeholders.sprite),
        concreteDecal: texture(this.placeholders.sprite),
        woodDecal: texture(this.placeholders.sprite),
        metalDecal: texture(this.placeholders.sprite),
        bloodDecal: texture(this.placeholders.sprite),
      },
    };
    this.projectedUniforms = {
      projectionDepth: texture(this.placeholders.depth),
      hasProjectionDepth: uniform(0),
      inverseViewProjection: uniform(new Matrix4()),
    };
    this.bloodUniforms = {
      decalTime: uniform(0),
      sunDirection: uniform(new Vector3(0, 1, 0)),
      sunColor: uniform(new Vector3()),
      bloodNormalAtlas: texture(this.placeholders.sprite),
      hasBloodNormal: uniform(0),
      actorProbes: texture3D(this.placeholders.volumeRGBA),
      probeOrigin: uniform(new Vector3()),
      probeInvSize: uniform(new Vector3()),
      probeHalfTexel: uniform(new Vector3()),
      hasActorProbes: uniform(0),
      actorProbeCube: texture3D(this.placeholders.volumeRGBA),
      actorProbeSun: texture3D(this.placeholders.volumeRed),
      actorProbeBoxes: texture(this.placeholders.floatRGBA),
      actorProbeFaceSize: uniform(new Vector3(1, 1, 1)),
      actorProbeBoxCount: uniform(0, 'int'),
    };

    const clipping = clippingPlanes !== null;
    const syncClipPlane = () => {
      const plane = this.clippingPlanes?.[0];
      if (plane) {
        this.shared.clipPlane.value.set(plane.normal.x, plane.normal.y, plane.normal.z, plane.constant);
      } else {
        this.shared.clipPlane.value.set(0, 0, 0, 1);
      }
    };

    // Draw over existing authored overlays and beneath water and the smoke composite.
    const { capacity, renderOrder } = DECAL_CONFIG;
    this.scorchMaterial = createSurfaceDecalMaterial(this.shared, { modulated: false, bulletPom: false, clipping });
    this.scorch = new DecalBatch(this.scorchMaterial, capacity.scorch, renderOrder.scorch);
    if (clipping) this.scorch.mesh.onBeforeRender = syncClipPlane;

    this.burnMaterial = createProjectedScorchMaterial(this.shared, this.projectedUniforms);
    this.burn = new DecalBatch(this.burnMaterial, capacity.burn, renderOrder.burn, true);
    this.burn.mesh.onBeforeRender = (renderer, scene, camera) => {
      const depth = effectLighting.get(scene)?.depth.value ?? null;
      const readable = depth !== null && renderer.getRenderTarget()?.depthTexture !== depth;
      this.projectedUniforms.projectionDepth.value = readable ? depth : this.placeholders.depth;
      this.projectedUniforms.hasProjectionDepth.value = readable ? 1 : 0;
      this.projectedUniforms.inverseViewProjection.value.multiplyMatrices(camera.matrixWorld, camera.projectionMatrixInverse);
    };

    this.bulletMaterial = createSurfaceDecalMaterial(this.shared, { modulated: false, bulletPom: true, clipping });
    this.bullet = new DecalBatch(this.bulletMaterial, capacity.bullet, renderOrder.bullet);
    if (clipping) this.bullet.mesh.onBeforeRender = syncClipPlane;

    const bloodMaterial = createBloodDecalMaterial(this.shared, this.bloodUniforms, clipping);
    this.blood = new Mesh(new BufferGeometry(), bloodMaterial);
    this.blood.onBeforeRender = (_renderer, scene) => {
      if (clipping) syncClipPlane();
      const lighting = effectLighting.get(scene);
      if (lighting === undefined) return;
      const { sunDirection: direction, sunColor: color } = lighting.map.lighting;
      this.bloodUniforms.sunDirection.value.set(direction[0], direction[2], -direction[1]);
      this.bloodUniforms.sunColor.value.set(...color);
      syncBloodProbeUniforms(this.bloodUniforms, lighting.uniforms, this.placeholders);
    };
    this.blood.frustumCulled = false;
    this.blood.renderOrder = renderOrder.blood;
    this.blood.visible = false;

    this.modulatedMaterial = createSurfaceDecalMaterial(this.shared, { modulated: true, bulletPom: true, clipping });
    this.modulatedBullets = new InstancedMesh(this.bullet.mesh.geometry, this.modulatedMaterial, capacity.bullet);
    this.modulatedBullets.instanceMatrix = this.bullet.mesh.instanceMatrix;
    this.modulatedBullets.count = 0;
    this.modulatedBullets.frustumCulled = false;
    this.modulatedBullets.renderOrder = renderOrder.modulatedBullets;
    if (clipping) this.modulatedBullets.onBeforeRender = syncClipPlane;
    this.bullet.mesh.add(this.modulatedBullets);
    this.root.add(this.scorch.mesh, this.burn.mesh, this.bullet.mesh, this.blood);
  }

  /** Controls TSL Bullet-Hole Crater POM strength (`0` = off, `1` = full depth). */
  setParallaxOcclusionStrength(strength: number): void {
    this.shared.decalPomStrength.value = clamp01(strength);
  }

  get parallaxOcclusionStrength(): number {
    return this.shared.decalPomStrength.value;
  }

  /** Currently bound native decal textures by slot name. */
  get decalTextures(): Readonly<Record<DecalTextureKey, Texture | null>> {
    return this.textureSlots;
  }

  setNativeSprites(sprites: NativeUtilitySpriteBundle | null): void {
    if (this.sprites === sprites) return;
    this.sprites = sprites;
    this.shared.hasDecals.value = sprites !== null ? 1 : 0;
    this.bloodNormalTexture?.dispose();
    const blood = sprites?.native.textures.bloodDecal;
    const level = blood?.mips[0];
    const hasBloodNormal = level?.width === BLOOD_DECAL_CONFIG.atlasNormalWidth
      && level.height === BLOOD_DECAL_CONFIG.atlasNormalHeight;
    this.bloodUniforms.hasBloodNormal.value = hasBloodNormal ? 1 : 0;
    this.bloodNormalTexture = blood !== undefined && hasBloodNormal ? createTexture(blood, false, 'clamp') : null;
    this.bloodUniforms.bloodNormalAtlas.value = this.bloodNormalTexture ?? this.placeholders.sprite;
    for (const id of DECAL_TEXTURES) {
      this.textureSlots[id]?.dispose();
      const srgb = id !== 'concreteDecal' && id !== 'woodDecal';
      const next = sprites === null ? null : createTexture(sprites.native.textures[id], srgb, 'clamp');
      this.textureSlots[id] = next;
      this.shared.textures[id].value = next ?? this.placeholders.sprite;
    }
  }

  /** Prepare outside the frame loop when the map or round changes. Use the whole round's
   * raw replay slice and absolute bounds so clips beginning mid-round inherit earlier marks. */
  setRound(replay: DecalReplay, roundStartTick: number, roundEndTick: number, surface: DecalSurface): void {
    const scorches: Decal[] = [];
    const seen = new Set<string>();
    const { heMaxFloorDrop, scorchSize, infernoFadeSeconds } = DECAL_CONFIG;
    for (const blast of replay.heDetonations) {
      if (blast.tick < roundStartTick || blast.tick > roundEndTick) continue;
      const key = `${blast.entity_id}:${blast.tick}`;
      if (seen.has(key)) continue;
      seen.add(key);
      const floor = surface.ground(blast.position, heMaxFloorDrop);
      if (floor === null || blast.position[2] - floor.position[2] > heMaxFloorDrop) continue;
      const seed = seedOf(key);
      scorches.push(decal(
        blast.tick,
        floor,
        scorchSize.baseWidth + seed * scorchSize.widthJitter,
        scorchSize.baseHeight + seed * scorchSize.heightJitter,
        scorchSize.opacity,
        SCORCH,
        seed * TAU,
      ));
    }
    const { geometry, ranges } = bloodMarks(replay, roundStartTick, roundEndTick, surface);
    this.blood.geometry.dispose();
    this.blood.geometry = geometry;
    this.blood.visible = false;
    this.round = {
      start: roundStartTick, end: roundEndTick, tickRate: replay.tickRate, fadeTicks: infernoFadeSeconds * replay.tickRate,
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
    this.bloodUniforms.decalTime.value = (currentTick - round.start) / round.tickRate;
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
    this.bulletMaterial.dispose();
    this.scorchMaterial.dispose();
    disposeDecalPlaceholders(this.placeholders);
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
  const { effectPhase, infernoKinds, infernoCellSize, infernoMaxFloorDrop, burnSize } = DECAL_CONFIG;
  const sites = new Map<string, InfernoSite>();
  for (let i = frameIndexAtTick(replay.frames, start - 1) + 1; i < replay.frames.length; i += 1) {
    const frame = replay.frames[i]!;
    if (frame.tick > end) break;
    for (const effect of frame.projectiles) {
      if (effect.phase !== effectPhase || !effect.active || effect.start_tick < start || frame.tick > effect.end_tick
        || !infernoKinds.has(effect.kind)) continue;
      let site = sites.get(effect.id);
      if (site === undefined) {
        site = { end: effect.end_tick, cells: new Set(), patches: [] };
        sites.set(effect.id, site);
      }
      site.end = Math.max(site.end, effect.end_tick);
      for (const flame of effect.flames) {
        const key = receiverKey(flame, infernoCellSize);
        if (site.cells.has(key)) continue;
        site.cells.add(key);
        const floor = surface.ground(flame, infernoMaxFloorDrop);
        if (floor === null) continue;
        const seed = seedOf(effect.id + key);
        site.patches.push(decal(
          frame.tick,
          floor,
          burnSize.baseWidth + seed * burnSize.widthJitter,
          burnSize.baseHeight + seed * burnSize.heightJitter,
          burnSize.opacity,
          BURN,
          seed * TAU,
        ));
      }
    }
  }
  const burns: BurnDecal[] = [];
  for (const site of sites.values()) for (const patch of site.patches) burns.push({ ...patch, extinguishedTick: site.end + 1 });
  return burns.toSorted((a, b) => a.tick - b.tick);
}

function bulletMarks(replay: DecalReplay, start: number, end: number, surface: WorldSurfaceQuery): BulletDecal[] {
  const bs = DECAL_CONFIG.bulletSize;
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
      const tile = BULLET_MATERIALS[contact.material ?? DECAL_SURFACE_MATERIAL.concrete];
      shape = decal(
        shot.tick,
        contact,
        (tile === WOOD ? bs.woodBaseWidth : bs.defaultBaseWidth) + seed * bs.widthJitter,
        bs.baseHeight + seed * bs.heightJitter,
        bs.opacity,
        tile,
        seed * TAU,
      );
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

const {
  traceDistance: BLOOD_TRACE_DISTANCE,
  receiverDepth: BLOOD_RECEIVER_DEPTH,
  burstSeconds: BLOOD_BURST_SECONDS,
} = BLOOD_DECAL_CONFIG;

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
  const hg = BLOOD_DECAL_CONFIG.hitgroup;
  if (event.headshot || event.hitgroup === hg.headId) return 64 - 18 * duck;
  if (event.hitgroup === hg.stomachId) return 41 - 13 * duck;
  if (event.hitgroup === hg.leftLegId || event.hitgroup === hg.rightLegId) return 22 - 5 * duck;
  if (event.hitgroup === hg.neckId) return 58 - 16 * duck;
  return 50 - 15 * duck;
}

/** ARPL traces have no actor ID. Associate by tick, shooter eye and distance to the finite victim segment. */
function matchedBloodTrace(traces: readonly ReplayBulletTrace[], tick: number, eye: Vector3, impact: Vector3) {
  const { eyeMatchRadiusSq, traceOvershoot, impactMatchRadiusSq } = BLOOD_DECAL_CONFIG;
  let best: { direction: Vector3; position: Vector3 } | undefined;
  let score = Infinity;
  const origin = new Vector3(), direction = new Vector3(), position = new Vector3();
  for (let i = frameIndexAtTick(traces, tick - 1) + 1; i < traces.length && traces[i]!.tick === tick; i += 1) {
    const shot = traces[i]!;
    origin.fromArray(shot.start);
    const eyeDistance = origin.distanceToSquared(eye);
    if (eyeDistance > eyeMatchRadiusSq) continue;
    direction.fromArray(shot.end).sub(origin);
    const length = direction.length();
    if (length === 0) continue;
    direction.divideScalar(length);
    const along = position.copy(impact).sub(origin).dot(direction);
    if (along < 0 || along > length + traceOvershoot) continue;
    position.copy(origin).addScaledVector(direction, Math.min(along, length));
    const miss = position.distanceToSquared(impact);
    if (miss > impactMatchRadiusSq || eyeDistance + miss >= score) continue;
    score = eyeDistance + miss;
    best = { direction: direction.clone(), position: position.clone() };
  }
  return best;
}

function bloodImpact(replay: DecalReplay, start: number, event: BloodEvent) {
  const ragdoll = 'weapon_item' in event ? event.ragdoll : null;
  const maxAge = Math.min(event.tick - start, replay.tickRate * BLOOD_DECAL_CONFIG.maxPlayerHistorySeconds);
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
    if (alignment < BLOOD_DECAL_CONFIG.triangleNormalDotMin && (!twoSided || alignment > -BLOOD_DECAL_CONFIG.triangleNormalDotMin)) return;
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
    const bc = BLOOD_DECAL_CONFIG;
    const count = lethal ? (event.headshot ? 3 : 2) + (seedOf(key) >= 0.5 ? 1 : 0)
      : event.headshot || event.damage >= bc.highDamageThreshold ? 2 : 1;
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
    const wall = hits.find((hit): hit is WorldSurfaceContact => hit !== null && Math.abs(hit.normal[2]) < bc.wallNormalZThreshold);
    const floor = wall === undefined
      ? hits.find((hit) => hit !== null && hit.normal[2] >= bc.wallNormalZThreshold)
        ?? surface.ground(feet, Math.max(0, BLOOD_TRACE_DISTANCE - Math.abs(position.z - feet[2])))
      : null;
    const firstVertex = vertices.position.length;
    const wallCentre = wall === undefined ? null : new Vector3(...wall.position);
    const previous = previousWallHits.get(event.victim_player_id);
    const repeated = wallCentre !== null && previous !== undefined &&
      event.tick - previous.tick <= BLOOD_BURST_SECONDS * replay.tickRate &&
      wallCentre.distanceToSquared(previous.position) <= bc.burstRadiusSq;
    if (wallCentre !== null) previousWallHits.set(event.victim_player_id, { tick: event.tick, position: wallCentre });
    const arterial = wall !== undefined && (lethal || event.headshot || event.damage >= bc.highDamageThreshold || repeated);
    for (let index = 0; index < count; index += 1) {
      const variation = `${key}:${index}`;
      const seed = seedOf(variation);
      const hit = hits[index];
      const receive = hit != null && Math.abs(hit.normal[2]) < bc.wallNormalZThreshold ? hit : wall ?? floor;
      if (receive == null) continue;
      const centre = new Vector3(...receive.position);
      const travel = cpuSmoothstep(24, 100, centre.distanceTo(position));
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
