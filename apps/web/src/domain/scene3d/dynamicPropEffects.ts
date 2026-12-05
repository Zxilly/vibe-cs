import {
  BufferGeometry, Color, DoubleSide, DynamicDrawUsage, Euler, Float32BufferAttribute, Group,
  InstancedBufferAttribute, InstancedMesh, Matrix4, type Plane, Quaternion, ShaderMaterial, Vector3,
} from 'three';

import type { MapDynamicProp, MapLighting } from '../../data/mapSceneBinary';
import type { ReplayDynamicProp } from '../../shared/desktop/generated/ReplayDynamicProp';
import { frameIndexAtTick } from '../map/replayModel';
import { mapBatchBounds } from './mapBatchBounds';
import type { RagdollSurfaceQuery as WorldSurfaceQuery } from './playerRagdoll';
import { generator, seedOf, smoothstep, TAU } from './utilityParticles';

type DebrisMaterial = 'glass' | 'wood' | 'metal';
type MaterialMetadata = Pick<MapDynamicProp, 'classname' | 'name' | 'model'> & {
  readonly materialNames?: readonly string[];
};

const MATERIALS = ['glass', 'wood', 'metal'] as const;
const LIFE = 1.1;
const FADE = 0.25;
const DUST_LIFE = 0.46;
const DUST_COUNT = 6;
const MAX_PIECES = 22;
const GRAVITY = 800;
const PHYSICS_HZ = 90;
const STEP = 1 / PHYSICS_HZ;
const SAMPLES = Math.round(LIFE * PHYSICS_HZ) + 1;
// Source x, y, z and the elapsed angular motion after impact damping.
const PATH_STRIDE = SAMPLES * 4;
const NO_TRACKS: readonly ReplayDynamicProp[] = [];

export function classifyBreakableMaterial(prop: MaterialMetadata): DebrisMaterial | null {
  const identify = (name: string): DebrisMaterial | null => {
    if (/glass|glazing|windscreen/i.test(name)) return 'glass';
    if (/shutter|wood|plank|timber|splinter/i.test(name)) return 'wood';
    if (/metal|steel|alumini?um|(?:^|[^a-z])(?:vents?|grates?|ducts?)(?=$|[^a-z])/i.test(name)) return 'metal';
    return null;
  };
  if (prop.classname === 'func_shatterglass') return 'glass';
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
  return prop.classname === 'func_breakable_surf' || /window|pane/i.test(label) ? 'glass' : null;
}

const LOOK = {
  glass: { piece: 0xc1e0e8, dust: 0xe1edf0, opacity: 0.60, shine: 1.15, bounce: 0.37, shape: [1.12, 0.95, 0.18] },
  wood: { piece: 0xb28250, dust: 0xcba270, opacity: 0.96, shine: 0.05, bounce: 0.31, shape: [1.75, 0.49, 0.29] },
  metal: { piece: 0x6f777d, dust: 0xb4b8b8, opacity: 0.96, shine: 0.68, bounce: 0.28, shape: [1.45, 0.67, 0.27] },
} as const;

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
};

const VERTEX = /* glsl */ `
  attribute vec3 burstStyle;
  attribute vec2 dustCorner;
  varying vec3 vStyle;
  varying vec2 vDust;
  varying vec3 vNormal;
  varying vec3 vEye;
  #include <clipping_planes_pars_vertex>

  void main() {
    vStyle = burstStyle;
    vDust = dustCorner;
    vec4 mvPosition;
    if (burstStyle.z > 0.5) {
      mvPosition = modelViewMatrix * instanceMatrix[3];
      mvPosition.xy += dustCorner * instanceMatrix[0].x;
      vNormal = vec3(0.0, 0.0, 1.0);
    } else {
      mat3 basis = mat3(instanceMatrix);
      vec3 scale2 = vec3(dot(basis[0], basis[0]), dot(basis[1], basis[1]), dot(basis[2], basis[2]));
      vNormal = normalMatrix * (basis * (normal / scale2));
      mvPosition = modelViewMatrix * instanceMatrix * vec4(position, 1.0);
    }
    vEye = -mvPosition.xyz;
    gl_Position = projectionMatrix * mvPosition;
    #include <clipping_planes_vertex>
  }
`;

const FRAGMENT = /* glsl */ `
  uniform vec3 pieceTint;
  uniform vec3 dustTint;
  uniform float shine;
  uniform vec3 sunDirection;
  uniform vec3 sunColor;
  varying vec3 vStyle;
  varying vec2 vDust;
  varying vec3 vNormal;
  varying vec3 vEye;
  #include <clipping_planes_pars_fragment>

  void main() {
    #include <clipping_planes_fragment>
    if (vStyle.z > 0.5) {
      float radius2 = dot(vDust, vDust);
      float cover = (1.0 - smoothstep(0.0, 1.0, radius2));
      gl_FragColor = vec4(dustTint * vStyle.y, vStyle.x * cover * cover);
    } else {
      vec3 n = normalize(vNormal) * (gl_FrontFacing ? 1.0 : -1.0);
      vec3 eye = normalize(vEye);
      vec3 sun = mat3(viewMatrix) * sunDirection;
      float diffuse = max(dot(n, sun), 0.0);
      float edge = 1.0 - max(dot(n, eye), 0.0);
      float specular = pow(max(dot(reflect(-sun, n), eye), 0.0), 32.0);
      vec3 lit = pieceTint * vStyle.y * (0.52 + sunColor * diffuse * 0.48);
      lit += shine * (sunColor * specular + pieceTint * edge * edge * 0.22);
      gl_FragColor = vec4(lit, vStyle.x);
    }
    #include <tonemapping_fragment>
    #include <colorspace_fragment>
  }
`;

function createPool(kind: DebrisMaterial, capacity: number) {
  const geometry = new BufferGeometry();
  const vertices = FACETS[kind];
  geometry.setAttribute('position', new Float32BufferAttribute(vertices, 3));
  geometry.computeVertexNormals();
  // Dust uses only the first two triangles. The other facets collapse to its centre.
  const corners = new Float32Array(vertices.length / 3 * 2);
  corners.set([-1, -1, 1, -1, 1, 1, -1, -1, 1, 1, -1, 1]);
  geometry.setAttribute('dustCorner', new Float32BufferAttribute(corners, 2));
  const styles = new InstancedBufferAttribute(new Float32Array(capacity * 3), 3).setUsage(DynamicDrawUsage);
  geometry.setAttribute('burstStyle', styles);
  const look = LOOK[kind];
  const material = new ShaderMaterial({
    uniforms: {
      pieceTint: { value: new Color(look.piece) }, dustTint: { value: new Color(look.dust) },
      sunDirection: { value: new Vector3() }, sunColor: { value: new Vector3() }, shine: { value: look.shine },
    },
    vertexShader: VERTEX, fragmentShader: FRAGMENT, transparent: true, depthWrite: false,
    side: DoubleSide, forceSinglePass: true,
  });
  const mesh = new InstancedMesh(geometry, material, capacity);
  mesh.name = `dynamic-prop-effects:${kind}`;
  mesh.frustumCulled = false;
  mesh.instanceMatrix.setUsage(DynamicDrawUsage);
  mesh.count = 0;
  mesh.visible = false;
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
    min.set(-6, -3, -6);
    max.set(6, 3, 6);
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
    paths: new Float32Array(MAX_PIECES * PATH_STRIDE), baked: null,
  };
}

function matchTracks(props: readonly MapDynamicProp[], tracks: readonly ReplayDynamicProp[]) {
  const breakables = tracks.filter((track) => track.kind === 'breakable');
  const candidates = [];
  // Mirror the intact placement's name, spawn tolerance and tie-breaking order.
  for (const prop of props) {
    const { name, pivotOrigin } = prop;
    for (const track of breakables) {
      const [x, y, z] = track.spawn_origin;
      const distance = Math.hypot(pivotOrigin[0] - x, pivotOrigin[1] - y, pivotOrigin[2] - z);
      const named = name !== null && name === track.name;
      if (distance <= 8) candidates.push({ prop, track, distance, priority: named ? 0 : 1 });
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
  const random = generator(seedOf(`${id}:${tick}`));
  const { kind, min, size, rotation, pivot } = asset;
  const centre = min.clone().addScaledVector(size, 0.5);
  const narrow = size.x <= size.y && size.x <= size.z ? 0 : size.y <= size.z ? 1 : 2;
  const wide = size.x >= size.y && size.x >= size.z ? 0 : size.y >= size.z ? 1 : 2;
  const unit = Math.max(1.4, Math.min(6.5, size.getComponent(wide) / 12));
  const count = 14 + Math.floor(random() * 9);
  const pieces: Piece[] = [];
  const dust: Particle[] = [];

  for (let i = 0; i < count + DUST_COUNT; i += 1) {
    const isDust = i >= count;
    const sizeFactor = 0.55 + random();
    const fraction = new Vector3(random(), random(), random());
    if (!isDust) fraction.setComponent(wide, (i + fraction.getComponent(wide)) / count);
    const local = fraction.multiply(size).add(min);
    const velocity = local.clone().sub(centre).divideScalar(Math.max(1, size.getComponent(wide))).multiplyScalar(145);
    const kick = (random() < 0.5 ? -1 : 1) * (45 + random() * 95);
    velocity.setComponent(narrow, velocity.getComponent(narrow) + kick);
    velocity.applyQuaternion(rotation);
    velocity.z += 25 + random() * 85;

    const origin = local.applyQuaternion(rotation).add(pivot);
    const tint = 0.64 + random() * 0.63;
    if (isDust) {
      dust.push({ origin, velocity: velocity.multiplyScalar(0.27), scale: new Vector3().setScalar(unit * sizeFactor), tint });
    } else {
      const scale = new Vector3(...LOOK[kind].shape).multiplyScalar(unit * sizeFactor);
      const axis = new Vector3(random() - 0.5, random() - 0.5, random() - 0.5).normalize();
      pieces.push({
        origin, velocity, scale, tint, axis, angle: random() * TAU, spin: 7 + random() * 20,
        radius: Math.max(1.5, scale.x * 0.64),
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
  const { asset, pieces } = event;
  const { paths } = asset;
  const lastStep = Math.min(SAMPLES - 1, Math.ceil((event.reset - event.tick) / tickRate * PHYSICS_HZ));
  for (let i = 0; i < pieces.length; i += 1) {
    const { origin, velocity, radius } = pieces[i]!;
    let { x, y, z } = origin;
    let vx = velocity.x, vy = velocity.y, vz = velocity.z;
    let angularTime = 0, angularSpeed = 1;
    let offset = i * PATH_STRIDE;
    for (let step = 0; step <= lastStep; step += 1, offset += 4) {
      paths[offset] = x;
      paths[offset + 1] = y;
      paths[offset + 2] = z;
      paths[offset + 3] = angularTime;
      if (step === lastStep) break;

      const previousZ = z;
      const tick = Math.min(event.reset - 0.000001, event.tick + (step + 1) / PHYSICS_HZ * tickRate);
      x += vx * STEP;
      y += vy * STEP;
      z += (vz - GRAVITY * STEP * 0.5) * STEP;
      vz -= GRAVITY * STEP;
      angularTime += angularSpeed * STEP;

      // Probe from the previous height so fast descending shards cannot tunnel through the floor.
      const floor = vz < 0 ? surface.sampleGround(x, y, previousZ, tick) : null;
      if (floor !== null && z < floor + radius) {
        z = floor + radius;
        vz = -vz * LOOK[asset.kind].bounce;
        vx *= 0.63;
        vy *= 0.63;
        angularSpeed *= 0.60;
        if (vz < 14) vz = 0;
      }

      point[0] = x;
      point[1] = y;
      point[2] = z;
      const hit = surface.resolveCollision?.(point, radius, tick);
      if (hit == null) continue;
      const nx = hit.normal[0], ny = hit.normal[1], nz = hit.normal[2];
      const push = hit.depth + 0.02;
      x += nx * push;
      y += ny * push;
      z += nz * push;
      const inward = vx * nx + vy * ny + vz * nz;
      if (inward >= 0) continue;
      const response = (0.7 + LOOK[asset.kind].bounce) * inward;
      vx = vx * 0.7 - nx * response;
      vy = vy * 0.7 - ny * response;
      vz = vz * 0.7 - nz * response;
      angularSpeed *= 0.6;
    }
  }
  asset.baked = event;
}

function upload(pool: Pool): void {
  const { mesh, styles, count, matricesRange, stylesRange } = pool;
  mesh.count = count;
  mesh.visible = count > 0;
  if (count === 0) return;

  matricesRange.count = count * 16;
  stylesRange.count = count * 3;
  mesh.instanceMatrix.updateRanges[0] = matricesRange;
  styles.updateRanges[0] = stylesRange;
  mesh.instanceMatrix.needsUpdate = true;
  styles.needsUpdate = true;
}

/** Samples short Source-space break bursts into world-space instanced draws. */
export class DynamicPropEffectsRenderer {
  readonly group = new Group();
  private readonly pools = { glass: createPool('glass', 1), wood: createPool('wood', 1), metal: createPool('metal', 1) };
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
    for (const kind of MATERIALS) this.attach(this.pools[kind]);
    this.setLighting(null);
  }

  setDynamicProps(props: readonly (MapDynamicProp & MaterialMetadata)[] | undefined): void {
    this.props = props?.filter((prop) => prop.kind === 'breakable') ?? [];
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
      const capacity = counts[kind] * (MAX_PIECES + DUST_COUNT);
      if (capacity > pool.capacity) {
        disposePool(pool);
        this.pools[kind] = createPool(kind, capacity);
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
      this.sunDirection.set(0.42, 0.82, 0.37).normalize();
      this.sunColor.set(1, 0.97, 0.92);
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
      if (tick >= event.tick + LIFE * tickRate) break;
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
    pool.mesh.material.clipping = true;
    pool.mesh.material.clippingPlanes = this.clippingPlanes;
    pool.mesh.material.uniforms.sunDirection!.value = this.sunDirection;
    pool.mesh.material.uniforms.sunColor!.value = this.sunColor;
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
    const { asset, pieces, dust } = event;
    const pool = this.pools[asset.kind];
    const surface = this.surface;
    if (surface !== null && asset.baked !== event) bakePaths(event, surface, tickRate, this.point);

    if (age < DUST_LIFE) {
      const opacity = 0.25 * (1 - smoothstep(0.06, DUST_LIFE, age));
      const drift = age * (1 - age * 0.7);
      for (let i = 0; i < dust.length; i += 1) {
        const puff = dust[i]!;
        const { origin, velocity } = puff;
        this.position.set(origin.x + velocity.x * drift, origin.z + velocity.z * drift, -origin.y - velocity.y * drift);
        this.dustScale.setScalar(puff.scale.x * (0.9 + 4.8 * age));
        this.matrix.compose(this.position, this.identity, this.dustScale);
        this.write(pool, opacity, puff.tint, 1);
      }
    }

    const opacity = LOOK[asset.kind].opacity * (1 - smoothstep(LIFE - FADE, LIFE, age));
    const sample = Math.min(SAMPLES - 1, age * PHYSICS_HZ);
    const sampleIndex = Math.min(SAMPLES - 2, Math.floor(sample));
    const fraction = sample - sampleIndex;
    for (let i = 0; i < pieces.length; i += 1) {
      const piece = pieces[i]!;
      let angularTime = age;
      if (surface === null) {
        const { origin, velocity } = piece;
        this.position.set(origin.x + velocity.x * age, origin.z + velocity.z * age - 0.5 * GRAVITY * age ** 2,
          -origin.y - velocity.y * age);
      } else {
        const paths = asset.paths;
        const offset = i * PATH_STRIDE + sampleIndex * 4;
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
