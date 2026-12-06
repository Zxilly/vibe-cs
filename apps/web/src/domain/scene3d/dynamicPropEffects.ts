import {
  BufferGeometry, Color, DoubleSide, DynamicDrawUsage, Euler, Float32BufferAttribute, Group,
  InstancedBufferAttribute, InstancedMesh, Matrix4, type Plane, Quaternion, Vector3, Vector4,
} from 'three';
import {
  Fn, If, attribute, cameraProjectionMatrix, cameraViewMatrix, dot, faceDirection, float,
  instancedBufferAttribute, mat3, max, modelNormalMatrix, modelViewMatrix, modelWorldMatrix,
  normalGeometry, normalize, positionGeometry, pow, reflect, smoothstep, uniform, varyingProperty, vec3, vec4,
} from 'three/tsl';
import { MeshBasicNodeMaterial, NodeUpdateType, type UniformNode } from 'three/webgpu';

import type { MapDynamicProp, MapLighting } from '../../data/mapSceneBinary';
import type { ReplayDynamicProp } from '../../shared/desktop/generated/ReplayDynamicProp';
import { frameIndexAtTick } from '../map/replayModel';
import { mapBatchBounds } from './mapBatchBounds';
import type { RagdollSurfaceQuery as WorldSurfaceQuery } from './playerRagdoll';
import { tslClipPlaneDiscard } from './tslCommon';
import { generator, seedOf, smoothstep as cpuSmoothstep, TAU } from './utilityParticles';

type DebrisMaterial = 'glass' | 'wood' | 'metal';
type MaterialMetadata = Pick<MapDynamicProp, 'classname' | 'name' | 'model'> & {
  readonly materialNames?: readonly string[];
};

const MATERIALS = ['glass', 'wood', 'metal'] as const;

const DEBRIS_PROP_KIND = {
  breakable: 'breakable',
  shatterglass: 'func_shatterglass',
  breakableSurf: 'func_breakable_surf',
} as const;

const DEBRIS_ATTRIBUTES = {
  position: 'position',
  dustCorner: 'dustCorner',
  burstStyle: 'burstStyle',
} as const;

const DEBRIS_MATERIAL_PATTERNS = {
  glass: /glass|glazing|windscreen/i,
  wood: /shutter|wood|plank|timber|splinter/i,
  metal: /metal|steel|alumini?um|(?:^|[^a-z])(?:vents?|grates?|ducts?)(?=$|[^a-z])/i,
  window: /window|pane/i,
} as const;

const DEBRIS_CONFIG = {
  lifeSeconds: 1.1,
  fadeSeconds: 0.25,
  dustLifeSeconds: 0.46,
  dustFadeStartSeconds: 0.06,
  dustCount: 6,
  maxPieces: 22,
  gravity: 800,
  physicsHz: 90,
  stepSeconds: 1 / 90,
  samples: Math.round(1.1 * 90) + 1,
  // Source x, y, z and the elapsed angular motion after impact damping.
  sampleStride: 4,
  pathStride: (Math.round(1.1 * 90) + 1) * 4,
  clipPlaneDisabled: [0, -1, 0, 1e7] as const,
  defaultBoundsMin: [-6, -3, -6] as const,
  defaultBoundsMax: [6, 3, 6] as const,
  matchTolerance: 8,
  burst: {
    minUnit: 1.4,
    maxUnit: 6.5,
    widthDivisor: 12,
    minPieces: 14,
    pieceVariance: 9,
    sizeMin: 0.55,
    spreadSpeed: 145,
    kickMin: 45,
    kickVariance: 95,
    upwardMin: 25,
    upwardVariance: 85,
    tintMin: 0.64,
    tintVariance: 0.63,
    dustVelocityScale: 0.27,
    spinMin: 7,
    spinVariance: 20,
    minRadius: 1.5,
    radiusScale: 0.64,
  },
  physics: {
    tickResetEpsilon: 0.000001,
    floorHorizontalDamping: 0.63,
    floorAngularDamping: 0.60,
    bounceStopSpeed: 14,
    collisionSlop: 0.02,
    wallTangentialDamping: 0.7,
    wallAngularDamping: 0.6,
  },
  dustVisual: {
    maxOpacity: 0.25,
    driftDrag: 0.7,
    baseScale: 0.9,
    growthRate: 4.8,
  },
  shading: {
    specularPower: 32.0,
    ambientFactor: 0.52,
    diffuseFactor: 0.48,
    fresnelFactor: 0.22,
  },
  defaultLighting: {
    sunDirection: [0.42, 0.82, 0.37] as const,
    sunColor: [1, 0.97, 0.92] as const,
  },
  matrixFloats: 16,
  styleFloats: 3,
} as const;

const NO_TRACKS: readonly ReplayDynamicProp[] = [];

export function classifyBreakableMaterial(prop: MaterialMetadata): DebrisMaterial | null {
  const identify = (name: string): DebrisMaterial | null => {
    if (DEBRIS_MATERIAL_PATTERNS.glass.test(name)) return 'glass';
    if (DEBRIS_MATERIAL_PATTERNS.wood.test(name)) return 'wood';
    if (DEBRIS_MATERIAL_PATTERNS.metal.test(name)) return 'metal';
    return null;
  };
  if (prop.classname === DEBRIS_PROP_KIND.shatterglass) return 'glass';
  const label = `${prop.model ?? ''} ${prop.name ?? ''}`;
  const named = identify(label);
  if (named !== null) return named;
  // VMSC v13 carries material indices without names. Use names if the caller has them.
  if (prop.materialNames !== undefined) {
    for (const name of prop.materialNames) {
      const material = identify(name);
      if (material !== null) return material;
    }
  }
  return prop.classname === DEBRIS_PROP_KIND.breakableSurf || DEBRIS_MATERIAL_PATTERNS.window.test(label) ? 'glass' : null;
}

interface DebrisLook {
  readonly piece: number;
  readonly dust: number;
  readonly opacity: number;
  readonly shine: number;
  readonly bounce: number;
  readonly shape: readonly [number, number, number];
}

const LOOK = {
  glass: { piece: 0xc1e0e8, dust: 0xe1edf0, opacity: 0.60, shine: 1.15, bounce: 0.37, shape: [1.12, 0.95, 0.18] },
  wood: { piece: 0xb28250, dust: 0xcba270, opacity: 0.96, shine: 0.05, bounce: 0.31, shape: [1.75, 0.49, 0.29] },
  metal: { piece: 0x6f777d, dust: 0xb4b8b8, opacity: 0.96, shine: 0.68, bounce: 0.28, shape: [1.45, 0.67, 0.27] },
} as const satisfies Record<DebrisMaterial, DebrisLook>;

// Non-indexed facets give the thin shard, pointed splinter and bent slat different silhouettes.
const FACETS = {
  glass: [
    -0.55, -0.33, 0, 0.46, -0.44, 0, -0.16, 0.10, 0.34,
    -0.16, 0.10, 0.34, 0.46, -0.44, 0, 0.33, 0.55, 0,
    -0.55, -0.33, 0, -0.16, 0.10, 0.34, 0.33, 0.55, 0,
  ],
  wood: [
    -0.56, -0.31, 0, 0.38, -0.49, -0.36, 0.61, 0.04, 0,
    -0.56, -0.31, 0, 0.61, 0.04, 0, 0.25, 0.55, 0.45,
    -0.56, -0.31, 0, 0.25, 0.55, 0.45, -0.32, 0.40, -0.13,
    -0.56, -0.31, 0, -0.32, 0.40, -0.13, 0.38, -0.49, -0.36,
    -0.32, 0.40, -0.13, 0.25, 0.55, 0.45, 0.61, 0.04, 0,
    -0.32, 0.40, -0.13, 0.61, 0.04, 0, 0.38, -0.49, -0.36,
  ],
  metal: [
    -0.55, -0.33, -0.43, -0.12, -0.47, 0.22, -0.47, 0.47, -0.39,
    -0.47, 0.47, -0.39, -0.12, -0.47, 0.22, 0.04, 0.50, 0.35,
    -0.12, -0.47, 0.22, 0.57, -0.44, -0.15, 0.04, 0.50, 0.35,
    0.04, 0.50, 0.35, 0.57, -0.44, -0.15, 0.46, 0.32, -0.24,
  ],
} as const satisfies Record<DebrisMaterial, readonly number[]>;

function syncClipPlaneUniform(planes: readonly Plane[]): UniformNode<'vec4', Vector4> {
  const [dx, dy, dz, dw] = DEBRIS_CONFIG.clipPlaneDisabled;
  const value = new Vector4(dx, dy, dz, dw);
  const node = uniform(value);
  node.onUpdate(() => {
    const plane = planes[0];
    if (plane !== undefined) value.set(plane.normal.x, plane.normal.y, plane.normal.z, plane.constant);
    else value.set(dx, dy, dz, dw);
  }, NodeUpdateType.RENDER);
  return node;
}

function createPool(
  kind: DebrisMaterial,
  capacity: number,
  sunDirection: Vector3,
  sunColor: Vector3,
  clippingPlanes: Plane[],
) {
  const geometry = new BufferGeometry();
  const vertices = FACETS[kind];
  geometry.setAttribute(DEBRIS_ATTRIBUTES.position, new Float32BufferAttribute(vertices, 3));
  geometry.computeVertexNormals();
  // Dust uses only the first two triangles. The other facets collapse to its centre.
  const corners = new Float32Array(vertices.length / 3 * 2);
  corners.set([-1, -1, 1, -1, 1, 1, -1, -1, 1, 1, -1, 1]);
  geometry.setAttribute(DEBRIS_ATTRIBUTES.dustCorner, new Float32BufferAttribute(corners, 2));
  const styles = new InstancedBufferAttribute(new Float32Array(capacity * DEBRIS_CONFIG.styleFloats), DEBRIS_CONFIG.styleFloats).setUsage(DynamicDrawUsage);
  geometry.setAttribute(DEBRIS_ATTRIBUTES.burstStyle, styles);
  const look = LOOK[kind];
  const pieceTintUniform = uniform(new Color(look.piece));
  const dustTintUniform = uniform(new Color(look.dust));
  const shineUniform = uniform(look.shine);
  const sunDirectionUniform = uniform(sunDirection);
  const sunColorUniform = uniform(sunColor);
  const clipPlaneUniform = syncClipPlaneUniform(clippingPlanes);

  const material = new MeshBasicNodeMaterial({
    transparent: true,
    depthWrite: false,
    side: DoubleSide,
    forceSinglePass: true,
  });
  material.clippingPlanes = clippingPlanes;

  const mesh = new InstancedMesh(geometry, material, capacity);
  mesh.name = `dynamic-prop-effects:${kind}`;
  mesh.frustumCulled = false;
  mesh.instanceMatrix.setUsage(DynamicDrawUsage);
  mesh.count = 0;
  mesh.visible = false;

  const vStyle = varyingProperty('vec3', 'vDebrisStyle');
  const vDust = varyingProperty('vec2', 'vDebrisDust');
  const vNormal = varyingProperty('vec3', 'vDebrisNormal');
  const vEye = varyingProperty('vec3', 'vDebrisEye');
  const vWorldPos = varyingProperty('vec3', 'vDebrisWorldPos');

  const instMatrix = instancedBufferAttribute<'mat4'>(mesh.instanceMatrix, 'mat4');
  const burstStyle = attribute(DEBRIS_ATTRIBUTES.burstStyle, 'vec3');
  const dustCorner = attribute(DEBRIS_ATTRIBUTES.dustCorner, 'vec2');

  material.vertexNode = Fn(() => {
    vStyle.assign(burstStyle);
    vDust.assign(dustCorner);

    const mvPosition = vec4(0.0).toVar();
    const worldPosition = vec3(0.0).toVar();
    const normalOut = vec3(0.0, 0.0, 1.0).toVar();

    If(burstStyle.z.greaterThan(0.5), () => {
      const origin = instMatrix.mul(vec4(0.0, 0.0, 0.0, 1.0));
      const mvOrigin = modelViewMatrix.mul(origin);
      const scaleX = instMatrix.mul(vec4(1.0, 0.0, 0.0, 0.0)).x;
      mvPosition.assign(vec4(mvOrigin.xy.add(dustCorner.mul(scaleX)), mvOrigin.z, mvOrigin.w));
      worldPosition.assign(modelWorldMatrix.mul(origin).xyz);
      normalOut.assign(vec3(0.0, 0.0, 1.0));
    }).Else(() => {
      const b0 = instMatrix.mul(vec4(1.0, 0.0, 0.0, 0.0)).xyz;
      const b1 = instMatrix.mul(vec4(0.0, 1.0, 0.0, 0.0)).xyz;
      const b2 = instMatrix.mul(vec4(0.0, 0.0, 1.0, 0.0)).xyz;
      const basis = mat3(b0, b1, b2);
      const scale2 = max(vec3(dot(b0, b0), dot(b1, b1), dot(b2, b2)), vec3(1e-8));
      normalOut.assign(modelNormalMatrix.mul(basis.mul(normalGeometry.div(scale2))));
      const localPos = instMatrix.mul(vec4(positionGeometry, 1.0));
      mvPosition.assign(modelViewMatrix.mul(localPos));
      worldPosition.assign(modelWorldMatrix.mul(localPos).xyz);
    });

    vNormal.assign(normalOut);
    vEye.assign(mvPosition.xyz.negate());
    vWorldPos.assign(worldPosition);
    return cameraProjectionMatrix.mul(mvPosition);
  })();

  material.colorNode = Fn(() => {
    tslClipPlaneDiscard(vWorldPos, clipPlaneUniform);
    const result = vec4(0.0).toVar();
    If(vStyle.z.greaterThan(0.5), () => {
      const radius2 = dot(vDust, vDust);
      const cover = float(1.0).sub(smoothstep(0.0, 1.0, radius2));
      result.assign(vec4(dustTintUniform.mul(vStyle.y), vStyle.x.mul(cover).mul(cover)));
    }).Else(() => {
      const { specularPower, ambientFactor, diffuseFactor, fresnelFactor } = DEBRIS_CONFIG.shading;
      const n = normalize(vNormal).mul(faceDirection);
      const eye = normalize(vEye);
      const sun = cameraViewMatrix.mul(vec4(sunDirectionUniform, 0.0)).xyz;
      const diffuse = max(dot(n, sun), 0.0);
      const edge = float(1.0).sub(max(dot(n, eye), 0.0));
      const specular = pow(max(dot(reflect(sun.negate(), n), eye), 0.0), specularPower);
      const lit = pieceTintUniform.mul(vStyle.y).mul(vec3(ambientFactor).add(sunColorUniform.mul(diffuse.mul(diffuseFactor))))
        .add(shineUniform.mul(sunColorUniform.mul(specular).add(pieceTintUniform.mul(edge.mul(edge).mul(fresnelFactor)))));
      result.assign(vec4(lit, vStyle.x));
    });
    return result;
  })();

  return { mesh, styles, capacity, count: 0, matricesRange: { start: 0, count: 0 }, stylesRange: { start: 0, count: 0 } };
}

type Pool = ReturnType<typeof createPool>;

function disposePool(pool: Pool): void {
  pool.mesh.removeFromParent();
  pool.mesh.dispose();
  pool.mesh.geometry.dispose();
  pool.mesh.material.dispose();
}

interface BoundProp {
  readonly prop: MapDynamicProp;
  readonly kind: DebrisMaterial;
  readonly min: Vector3;
  readonly size: Vector3;
  readonly rotation: Quaternion;
  readonly pivot: Vector3;
  readonly paths: Float32Array;
  baked: BreakEvent | null;
}

interface Particle {
  readonly origin: Vector3;
  readonly velocity: Vector3;
  readonly scale: Vector3;
  readonly tint: number;
}

interface Piece extends Particle {
  readonly axis: Vector3;
  readonly angle: number;
  readonly spin: number;
  readonly radius: number;
}

interface BreakEvent {
  readonly tick: number;
  readonly reset: number;
  readonly asset: BoundProp;
  readonly pieces: readonly Piece[];
  readonly dust: readonly Particle[];
}

function bindProp(prop: MapDynamicProp, kind: DebrisMaterial): BoundProp {
  const min = new Vector3(Infinity, Infinity, Infinity);
  const max = new Vector3(-Infinity, -Infinity, -Infinity);
  for (const batch of prop.batches) {
    if (batch.overlay || batch.positions.length === 0) continue;
    const bounds = mapBatchBounds(batch.positions);
    min.min(bounds.min);
    max.max(bounds.max);
  }
  if (min.x === Infinity) {
    min.set(...DEBRIS_CONFIG.defaultBoundsMin);
    max.set(...DEBRIS_CONFIG.defaultBoundsMax);
  } else {
    const origin = new Vector3(...prop.origin);
    const step = new Vector3(...prop.step);
    min.multiply(step).add(origin);
    max.multiply(step).add(origin);
  }
  const [pitch, yaw, roll] = prop.initialAngles;
  const radians = Math.PI / 180;
  const rotation = new Quaternion().setFromEuler(new Euler(roll * radians, pitch * radians, yaw * radians, 'ZYX'));
  return {
    prop, kind, min, size: max.sub(min), rotation, pivot: new Vector3(...prop.pivotOrigin),
    paths: new Float32Array(DEBRIS_CONFIG.maxPieces * DEBRIS_CONFIG.pathStride), baked: null,
  };
}

function matchTracks(props: readonly MapDynamicProp[], tracks: readonly ReplayDynamicProp[]) {
  const breakables = tracks.filter((track) => track.kind === DEBRIS_PROP_KIND.breakable);
  const candidates = [];
  // Mirror the intact placement's name, spawn tolerance and tie-breaking order.
  for (const prop of props) {
    const { name, pivotOrigin } = prop;
    for (const track of breakables) {
      const [x, y, z] = track.spawn_origin;
      const distance = Math.hypot(pivotOrigin[0] - x, pivotOrigin[1] - y, pivotOrigin[2] - z);
      const named = name !== null && name === track.name;
      if (distance <= DEBRIS_CONFIG.matchTolerance) candidates.push({ prop, track, distance, priority: named ? 0 : 1 });
      else if (named && props.filter((other) => other.name === name).length === 1
        && breakables.filter((other) => other.name === name).length === 1) {
        candidates.push({ prop, track, distance, priority: 2 });
      }
    }
  }
  candidates.sort((a, b) => a.priority - b.priority || a.distance - b.distance
    || a.prop.entityIndex - b.prop.entityIndex || a.track.id - b.track.id);
  const matchedProps = new Set<MapDynamicProp>();
  const matchedTracks = new Set<ReplayDynamicProp>();
  return candidates.filter(({ prop, track }) => {
    if (matchedProps.has(prop) || matchedTracks.has(track)) return false;
    matchedProps.add(prop);
    matchedTracks.add(track);
    return true;
  });
}

function createBurst(asset: BoundProp, id: number, tick: number, reset: number): BreakEvent {
  const { burst, dustCount } = DEBRIS_CONFIG;
  const random = generator(seedOf(`${id}:${tick}`));
  const { kind, min, size, rotation, pivot } = asset;
  const centre = min.clone().addScaledVector(size, 0.5);
  const narrow = size.x <= size.y && size.x <= size.z ? 0 : size.y <= size.z ? 1 : 2;
  const wide = size.x >= size.y && size.x >= size.z ? 0 : size.y >= size.z ? 1 : 2;
  const unit = Math.max(burst.minUnit, Math.min(burst.maxUnit, size.getComponent(wide) / burst.widthDivisor));
  const count = burst.minPieces + Math.floor(random() * burst.pieceVariance);
  const pieces: Piece[] = [];
  const dust: Particle[] = [];

  for (let i = 0; i < count + dustCount; i += 1) {
    const isDust = i >= count;
    const sizeFactor = burst.sizeMin + random();
    const fraction = new Vector3(random(), random(), random());
    if (!isDust) fraction.setComponent(wide, (i + fraction.getComponent(wide)) / count);
    const local = fraction.multiply(size).add(min);
    const velocity = local.clone().sub(centre).divideScalar(Math.max(1, size.getComponent(wide))).multiplyScalar(burst.spreadSpeed);
    const kick = (random() < 0.5 ? -1 : 1) * (burst.kickMin + random() * burst.kickVariance);
    velocity.setComponent(narrow, velocity.getComponent(narrow) + kick);
    velocity.applyQuaternion(rotation);
    velocity.z += burst.upwardMin + random() * burst.upwardVariance;

    const origin = local.applyQuaternion(rotation).add(pivot);
    const tint = burst.tintMin + random() * burst.tintVariance;
    if (isDust) {
      dust.push({ origin, velocity: velocity.multiplyScalar(burst.dustVelocityScale), scale: new Vector3().setScalar(unit * sizeFactor), tint });
    } else {
      const scale = new Vector3(...LOOK[kind].shape).multiplyScalar(unit * sizeFactor);
      const axis = new Vector3(random() - 0.5, random() - 0.5, random() - 0.5).normalize();
      pieces.push({
        origin, velocity, scale, tint, axis, angle: random() * TAU, spin: burst.spinMin + random() * burst.spinVariance,
        radius: Math.max(burst.minRadius, scale.x * burst.radiusScale),
      });
    }
  }
  return { tick, reset, asset, pieces, dust };
}

function indexBreaks(props: readonly MapDynamicProp[], assets: ReadonlyMap<MapDynamicProp, BoundProp>,
  tracks: readonly ReplayDynamicProp[]): readonly BreakEvent[] {
  const events: BreakEvent[] = [];
  for (const { prop, track } of matchTracks(props, tracks)) {
    const asset = assets.get(prop);
    if (asset === undefined) continue;
    let reset = Infinity;
    for (let i = track.states.length - 1; i >= 0; i -= 1) {
      const state = track.states[i]!;
      if (state.intact) reset = state.tick;
      // Follow the placement's implicit intact state before its first replay keyframe.
      else if (track.states[i - 1]?.intact ?? true) events.push(createBurst(asset, track.id, state.tick, reset));
    }
  }
  return events.toSorted((a, b) => a.tick - b.tick || a.asset.prop.entityIndex - b.asset.prop.entityIndex);
}

type MutablePoint = [number, number, number];

function bakePaths(event: BreakEvent, surface: WorldSurfaceQuery, tickRate: number, point: MutablePoint): void {
  const { samples, physicsHz, stepSeconds, gravity, pathStride, sampleStride, physics } = DEBRIS_CONFIG;
  const { asset, pieces } = event;
  const { paths } = asset;
  const lastStep = Math.min(samples - 1, Math.ceil((event.reset - event.tick) / tickRate * physicsHz));
  for (let i = 0; i < pieces.length; i += 1) {
    const { origin, velocity, radius } = pieces[i]!;
    let { x, y, z } = origin;
    let vx = velocity.x, vy = velocity.y, vz = velocity.z;
    let angularTime = 0, angularSpeed = 1;
    let offset = i * pathStride;
    for (let step = 0; step <= lastStep; step += 1, offset += sampleStride) {
      paths[offset] = x;
      paths[offset + 1] = y;
      paths[offset + 2] = z;
      paths[offset + 3] = angularTime;
      if (step === lastStep) break;

      const previousZ = z;
      const tick = Math.min(event.reset - physics.tickResetEpsilon, event.tick + (step + 1) / physicsHz * tickRate);
      x += vx * stepSeconds;
      y += vy * stepSeconds;
      z += (vz - gravity * stepSeconds * 0.5) * stepSeconds;
      vz -= gravity * stepSeconds;
      angularTime += angularSpeed * stepSeconds;

      // Probe from the previous height so fast descending shards cannot tunnel through the floor.
      const floor = vz < 0 ? surface.sampleGround(x, y, previousZ, tick) : null;
      if (floor !== null && z < floor + radius) {
        z = floor + radius;
        vz = -vz * LOOK[asset.kind].bounce;
        vx *= physics.floorHorizontalDamping;
        vy *= physics.floorHorizontalDamping;
        angularSpeed *= physics.floorAngularDamping;
        if (vz < physics.bounceStopSpeed) vz = 0;
      }

      point[0] = x;
      point[1] = y;
      point[2] = z;
      const hit = surface.resolveCollision?.(point, radius, tick);
      if (hit == null) continue;
      const nx = hit.normal[0], ny = hit.normal[1], nz = hit.normal[2];
      const push = hit.depth + physics.collisionSlop;
      x += nx * push;
      y += ny * push;
      z += nz * push;
      const inward = vx * nx + vy * ny + vz * nz;
      if (inward >= 0) continue;
      const response = (physics.wallTangentialDamping + LOOK[asset.kind].bounce) * inward;
      vx = vx * physics.wallTangentialDamping - nx * response;
      vy = vy * physics.wallTangentialDamping - ny * response;
      vz = vz * physics.wallTangentialDamping - nz * response;
      angularSpeed *= physics.wallAngularDamping;
    }
  }
  asset.baked = event;
}

function upload(pool: Pool): void {
  const { mesh, styles, count, matricesRange, stylesRange } = pool;
  mesh.count = count;
  mesh.visible = count > 0;
  if (count === 0) return;

  matricesRange.count = count * DEBRIS_CONFIG.matrixFloats;
  stylesRange.count = count * DEBRIS_CONFIG.styleFloats;
  mesh.instanceMatrix.updateRanges[0] = matricesRange;
  styles.updateRanges[0] = stylesRange;
  mesh.instanceMatrix.needsUpdate = true;
  styles.needsUpdate = true;
}

/** Samples short Source-space break bursts into world-space instanced draws. */
export class DynamicPropEffectsRenderer {
  readonly group = new Group();
  private readonly pools: Record<DebrisMaterial, Pool>;
  private props: readonly MapDynamicProp[] = [];
  private readonly assets = new Map<MapDynamicProp, BoundProp>();
  private tracks: readonly ReplayDynamicProp[] | null = null;
  private events: readonly BreakEvent[] = [];
  private surface: WorldSurfaceQuery | null = null;
  private readonly sunDirection = new Vector3();
  private readonly sunColor = new Vector3();
  private readonly position = new Vector3();
  private readonly orientation = new Quaternion();
  private readonly identity = new Quaternion();
  private readonly dustScale = new Vector3();
  private readonly matrix = new Matrix4();
  private readonly point: MutablePoint = [0, 0, 0];
  private lastTick = NaN;
  private lastRate = NaN;

  constructor(private readonly clippingPlanes: Plane[] = []) {
    this.group.name = 'dynamic-prop-effects';
    this.group.visible = false;
    this.pools = {
      glass: createPool('glass', 1, this.sunDirection, this.sunColor, this.clippingPlanes),
      wood: createPool('wood', 1, this.sunDirection, this.sunColor, this.clippingPlanes),
      metal: createPool('metal', 1, this.sunDirection, this.sunColor, this.clippingPlanes),
    };
    for (const kind of MATERIALS) this.attach(this.pools[kind]);
    this.setLighting(null);
  }

  setDynamicProps(props: readonly (MapDynamicProp & MaterialMetadata)[] | undefined): void {
    this.props = props?.filter((prop) => prop.kind === DEBRIS_PROP_KIND.breakable) ?? [];
    this.assets.clear();
    const counts = { glass: 0, wood: 0, metal: 0 };
    for (const prop of this.props) {
      const kind = classifyBreakableMaterial(prop);
      if (kind === null) continue;
      this.assets.set(prop, bindProp(prop, kind));
      counts[kind] += 1;
    }
    this.tracks = null;
    this.events = [];
    for (const kind of MATERIALS) {
      const pool = this.pools[kind];
      const capacity = counts[kind] * (DEBRIS_CONFIG.maxPieces + DEBRIS_CONFIG.dustCount);
      if (capacity > pool.capacity) {
        disposePool(pool);
        this.pools[kind] = createPool(kind, capacity, this.sunDirection, this.sunColor, this.clippingPlanes);
        this.attach(this.pools[kind]);
      }
    }
    this.clearDraws();
  }

  setSurfaceQuery(query: WorldSurfaceQuery | null): void {
    if (query === this.surface) return;
    this.surface = query;
    for (const asset of this.assets.values()) asset.baked = null;
    this.lastTick = NaN;
  }

  setLighting(lighting: MapLighting | null): void {
    if (lighting === null) {
      this.sunDirection.set(...DEBRIS_CONFIG.defaultLighting.sunDirection).normalize();
      this.sunColor.set(...DEBRIS_CONFIG.defaultLighting.sunColor);
      return;
    }
    const [x, y, z] = lighting.sunDirection;
    this.sunDirection.set(x, z, -y).normalize();
    const color = lighting.sunColor;
    const intensity = Math.max(1, color[0], color[1], color[2]);
    this.sunColor.fromArray(color).divideScalar(intensity);
  }

  update(replayDynamicProps: readonly ReplayDynamicProp[] | undefined, tick: number, tickRate: number): void {
    const tracks = replayDynamicProps ?? NO_TRACKS;
    const tracksChanged = tracks !== this.tracks;
    if (tracksChanged) {
      this.tracks = tracks;
      this.events = indexBreaks(this.props, this.assets, tracks);
    }
    if (tracksChanged || tickRate !== this.lastRate) {
      for (const asset of this.assets.values()) asset.baked = null;
      this.lastTick = NaN;
      this.lastRate = tickRate;
    }
    if (tick === this.lastTick) return;
    this.lastTick = tick;
    for (let i = 0; i < MATERIALS.length; i += 1) this.pools[MATERIALS[i]!].count = 0;

    const events = this.events;
    const latest = frameIndexAtTick(events, tick);
    for (let i = latest; i >= 0; i -= 1) {
      const event = events[i]!;
      if (tick >= event.tick + DEBRIS_CONFIG.lifeSeconds * tickRate) break;
      if (tick < event.reset) this.renderBurst(event, (tick - event.tick) / tickRate, tickRate);
    }
    for (let i = 0; i < MATERIALS.length; i += 1) upload(this.pools[MATERIALS[i]!]);
    this.group.visible = this.pools.glass.count + this.pools.wood.count + this.pools.metal.count > 0;
  }

  dispose(): void {
    for (const kind of MATERIALS) disposePool(this.pools[kind]);
    this.group.removeFromParent();
    this.props = [];
    this.assets.clear();
    this.events = [];
    this.tracks = null;
    this.surface = null;
  }

  private attach(pool: Pool): void {
    this.group.add(pool.mesh);
  }

  private clearDraws(): void {
    this.group.visible = false;
    this.lastTick = NaN;
    for (const kind of MATERIALS) {
      const pool = this.pools[kind];
      pool.count = 0;
      upload(pool);
    }
  }

  private renderBurst(event: BreakEvent, age: number, tickRate: number): void {
    const {
      dustLifeSeconds, dustFadeStartSeconds, dustVisual, lifeSeconds, fadeSeconds,
      samples, physicsHz, gravity, pathStride, sampleStride,
    } = DEBRIS_CONFIG;
    const { asset, pieces, dust } = event;
    const pool = this.pools[asset.kind];
    const surface = this.surface;
    if (surface !== null && asset.baked !== event) bakePaths(event, surface, tickRate, this.point);

    if (age < dustLifeSeconds) {
      const opacity = dustVisual.maxOpacity * (1 - cpuSmoothstep(dustFadeStartSeconds, dustLifeSeconds, age));
      const drift = age * (1 - age * dustVisual.driftDrag);
      for (let i = 0; i < dust.length; i += 1) {
        const puff = dust[i]!;
        const { origin, velocity } = puff;
        this.position.set(origin.x + velocity.x * drift, origin.z + velocity.z * drift, -origin.y - velocity.y * drift);
        this.dustScale.setScalar(puff.scale.x * (dustVisual.baseScale + dustVisual.growthRate * age));
        this.matrix.compose(this.position, this.identity, this.dustScale);
        this.write(pool, opacity, puff.tint, 1);
      }
    }

    const opacity = LOOK[asset.kind].opacity * (1 - cpuSmoothstep(lifeSeconds - fadeSeconds, lifeSeconds, age));
    const sample = Math.min(samples - 1, age * physicsHz);
    const sampleIndex = Math.min(samples - 2, Math.floor(sample));
    const fraction = sample - sampleIndex;
    for (let i = 0; i < pieces.length; i += 1) {
      const piece = pieces[i]!;
      let angularTime = age;
      if (surface === null) {
        const { origin, velocity } = piece;
        this.position.set(origin.x + velocity.x * age, origin.z + velocity.z * age - 0.5 * gravity * age ** 2,
          -origin.y - velocity.y * age);
      } else {
        const paths = asset.paths;
        const offset = i * pathStride + sampleIndex * sampleStride;
        const x = paths[offset]!, y = paths[offset + 1]!, z = paths[offset + 2]!, a = paths[offset + 3]!;
        this.position.set(x + (paths[offset + 4]! - x) * fraction,
          z + (paths[offset + 6]! - z) * fraction, -y - (paths[offset + 5]! - y) * fraction);
        angularTime = a + (paths[offset + 7]! - a) * fraction;
      }
      this.orientation.setFromAxisAngle(piece.axis, piece.angle + piece.spin * angularTime);
      this.matrix.compose(this.position, this.orientation, piece.scale);
      this.write(pool, opacity, piece.tint, 0);
    }
  }

  private write(pool: Pool, opacity: number, tint: number, dust: number): void {
    const index = pool.count;
    pool.mesh.setMatrixAt(index, this.matrix);
    pool.styles.setXYZ(index, opacity, tint, dust);
    pool.count += 1;
  }
}
