/** Source units, Z up. Collision queries must be static for a replay/map pair. */
export type RagdollPoint = readonly [number, number, number];
type Point = [number, number, number];
export interface RagdollContact {
  /** Unit normal pointing out of the solid. */
  readonly normal: RagdollPoint;
  readonly depth: number;
}

export interface RagdollSurfaceQuery {
  sampleGround(x: number, y: number, z: number): number | null;
  /** Sphere contact against map geometry, including stair risers, walls and slopes. */
  resolveCollision?(point: RagdollPoint, radius: number): RagdollContact | null;
}

export type RagdollHitZone = 'head' | 'chest' | 'stomach';
export const RAGDOLL_HZ = 60;
export const RAGDOLL_SECONDS = 1.5;
const STEPS = RAGDOLL_HZ * RAGDOLL_SECONDS;
const DT = 1 / RAGDOLL_HZ;
const GRAVITY = 800 * DT * DT;
const ITERATIONS = 8;
/** Over-relax hard links to recover contact-induced length error within eight sweeps. */
const LINK_RELAXATION = 1.3;

// Offsets in the position arrays, in skeleton order. The spine/shoulder and
// pelvis/hip triangles carry roll for the skinned torso.
const PELVIS = 0, CHEST = 3, NECK = 6, HEAD = 9;
const SHOULDER_L = 12, ELBOW_L = 15, HAND_L = 18, SHOULDER_R = 21, ELBOW_R = 24, HAND_R = 27;
const HIP_L = 30, KNEE_L = 33, ANKLE_L = 36, HIP_R = 39, KNEE_R = 42, ANKLE_R = 45;
const WIDTH = 48;
const NAMES = ['pelvis', 'spine_2', 'neck_0', 'head_0',
  'arm_upper_l', 'arm_lower_l', 'hand_l', 'arm_upper_r', 'arm_lower_r', 'hand_r',
  'leg_upper_l', 'leg_lower_l', 'ankle_l', 'leg_upper_r', 'leg_lower_r', 'ankle_r'] as const;
const RADII = [7, 7, 4, 5.5, 5.5, 4, 3.5, 5.5, 4, 3.5, 6, 4.5, 4.5, 6, 4.5, 4.5] as const;
const INV_MASS = [0.35, 0.35, 1, 0.7, 0.7, 1, 1.6, 0.7, 1, 1.6, 0.55, 0.8, 1.2, 0.55, 0.8, 1.2] as const;
const LINKS = [
  [PELVIS, CHEST], [CHEST, NECK], [NECK, HEAD],
  [NECK, SHOULDER_L], [NECK, SHOULDER_R], [CHEST, SHOULDER_L], [CHEST, SHOULDER_R], [SHOULDER_L, SHOULDER_R],
  [SHOULDER_L, ELBOW_L], [ELBOW_L, HAND_L], [SHOULDER_R, ELBOW_R], [ELBOW_R, HAND_R],
  [PELVIS, HIP_L], [PELVIS, HIP_R], [HIP_L, HIP_R], [CHEST, HIP_L], [CHEST, HIP_R],
  [HIP_L, KNEE_L], [KNEE_L, ANKLE_L], [HIP_R, KNEE_R], [KNEE_R, ANKLE_R],
] as const;

interface Distance {
  readonly a: number;
  readonly b: number;
  readonly min: number;
  readonly max: number;
  readonly weight: number;
}

interface Hinge {
  readonly a: number;
  readonly joint: number;
  readonly b: number;
  readonly side: number;
}

const HINGES: readonly Hinge[] = [
  { a: HIP_L, joint: KNEE_L, b: ANKLE_L, side: 0 },
  { a: HIP_R, joint: KNEE_R, b: ANKLE_R, side: 0 },
  { a: SHOULDER_L, joint: ELBOW_L, b: HAND_L, side: 0.7 },
  { a: SHOULDER_R, joint: ELBOW_R, b: HAND_R, side: -0.7 },
];

export interface RagdollRig {
  readonly nodes: readonly { readonly bone: number; readonly name: string; readonly radius: number }[];
  readonly distances: readonly Distance[];
}

function distance(p: ArrayLike<number>, a: number, b: number): number {
  return Math.hypot(p[b]! - p[a]!, p[b + 1]! - p[a + 1]!, p[b + 2]! - p[a + 2]!);
}

export function createRagdollRig(names: ReadonlyMap<string, number>, bind: ArrayLike<number>): RagdollRig | null {
  const bones = NAMES.map((name) => names.get(name) ?? -1);
  if (bones.includes(-1)) return null;
  const nodes = bones.map((bone, i) => ({ bone, name: NAMES[i]!, radius: RADII[i]! }));
  const length = (a: number, b: number) => distance(bind, bones[a / 3]! * 3, bones[b / 3]! * 3);
  const links: Distance[] = LINKS.map(([a, b]) => {
    const rest = length(a, b);
    return { a, b, min: rest, max: rest, weight: LINK_RELAXATION };
  });
  const distances: Distance[] = [];
  // Chord limits constrain the angle without a trigonometric solve per step.
  for (const { a, joint, b } of HINGES) {
    const upper = length(a, joint), lower = length(joint, b);
    const minAngle = (joint === KNEE_L || joint === KNEE_R) ? 43 : 36;
    const min = Math.sqrt(upper * upper + lower * lower - 2 * upper * lower * Math.cos(minAngle * Math.PI / 180));
    distances.push({ a, b, min, max: upper + lower, weight: 0.75 });
  }
  distances.push({ a: PELVIS, b: NECK, min: length(PELVIS, NECK) * 0.96, max: Infinity, weight: 0.85 });
  distances.push({ a: CHEST, b: HEAD, min: length(CHEST, HEAD) * 0.87, max: Infinity, weight: 0.65 });
  // Bend before the hard links. Project shorter joints last because a small
  // contact correction is proportionally larger on those links.
  distances.push(...links.sort((a, b) => b.min - a.min));
  return { nodes, distances };
}

export interface RagdollLaunch {
  /** World-space joint centres in rig order. */
  readonly positions: ArrayLike<number>;
  readonly yaw: number;
  readonly velocity: RagdollPoint;
  /** Velocity change on impact, in Source units/s. */
  readonly impulse: RagdollPoint;
  readonly hitZone?: RagdollHitZone | undefined;
  readonly forceBone?: string | number | undefined;
  readonly groundZ: number;
  readonly surface?: RagdollSurfaceQuery | undefined;
}

export interface RagdollTrajectory {
  readonly keyframes: Float32Array;
  /** Cached as offsets from the launch pelvis, preserving precision far from world zero. */
  readonly origin: RagdollPoint;
  /** Across a support edge, hold the last valid pose until the next step. */
  readonly supportEdges: Uint8Array;
}

function constrainDistance(p: Float64Array, normal: Float64Array, { a, b, min, max, weight }: Distance): void {
  const x = p[b]! - p[a]!, y = p[b + 1]! - p[a + 1]!, z = p[b + 2]! - p[a + 2]!;
  const length = Math.sqrt(x * x + y * y + z * z);
  const target = length < min ? min : length > max ? max : length;
  if (target === length || length < 1e-6) return;
  const ma = INV_MASS[a / 3]!, mb = INV_MASS[b / 3]!;
  const error = length - target;
  const anx = normal[a]!, any = normal[a + 1]!, anz = normal[a + 2]!;
  const bnx = normal[b]!, bny = normal[b + 1]!, bnz = normal[b + 2]!;
  const an = x * anx + y * any + z * anz, bn = x * bnx + y * bny + z * bnz;
  // A supported joint has zero inverse mass in the inward contact direction.
  const anIn = an * error < 0 ? an : 0, bnIn = bn * error > 0 ? bn : 0;
  const response = ma + mb - (ma * anIn * anIn + mb * bnIn * bnIn) / (length * length);
  const k = weight * error / (length * Math.max(0.2, response));
  p[a] = p[a]! + (x - anx * anIn) * k * ma;
  p[a + 1] = p[a + 1]! + (y - any * anIn) * k * ma;
  p[a + 2] = p[a + 2]! + (z - anz * anIn) * k * ma;
  p[b] = p[b]! - (x - bnx * bnIn) * k * mb;
  p[b + 1] = p[b + 1]! - (y - bny * bnIn) * k * mb;
  p[b + 2] = p[b + 2]! - (z - bnz * bnIn) * k * mb;
}

function constrainHinges(p: Float64Array): void {
  const ux = p[CHEST]! - p[PELVIS]!, uy = p[CHEST + 1]! - p[PELVIS + 1]!, uz = p[CHEST + 2]! - p[PELVIS + 2]!;
  const lx = p[HIP_L]! - p[HIP_R]!, ly = p[HIP_L + 1]! - p[HIP_R + 1]!, lz = p[HIP_L + 2]! - p[HIP_R + 2]!;
  const fx = ly * uz - lz * uy, fy = lz * ux - lx * uz, fz = lx * uy - ly * ux;
  const forward = Math.sqrt(fx * fx + fy * fy + fz * fz);
  const lateral = Math.sqrt(lx * lx + ly * ly + lz * lz);
  if (forward < 1e-6 || lateral < 1e-6) return;
  for (const { a, joint, b, side } of HINGES) {
    const dx = p[b]! - p[a]!, dy = p[b + 1]! - p[a + 1]!, dz = p[b + 2]! - p[a + 2]!;
    // Elbows bend with the hand coming in front of the torso, knees with
    // the ankle coming behind it. Project the hinge direction off the chord.
    const reverse = side === 0 ? 1 : -1;
    let x = reverse * fx / forward + side * lx / lateral;
    let y = reverse * fy / forward + side * ly / lateral;
    let z = reverse * fz / forward + side * lz / lateral;
    const chord2 = dx * dx + dy * dy + dz * dz;
    if (chord2 < 1e-6) continue;
    const along = (x * dx + y * dy + z * dz) / chord2;
    x -= along * dx; y -= along * dy; z -= along * dz;
    const norm2 = x * x + y * y + z * z;
    const bend = (p[joint]! - p[a]!) * x + (p[joint + 1]! - p[a + 1]!) * y + (p[joint + 2]! - p[a + 2]!) * z;
    if (bend >= 0 || norm2 < 0.06) continue;
    const amount = Math.min(2, -bend / norm2) * (side === 0 ? 0.85 : 0.45);
    p[joint] = p[joint]! + x * amount;
    p[joint + 1] = p[joint + 1]! + y * amount;
    p[joint + 2] = p[joint + 2]! + z * amount;
  }
}

function collide(p: Float64Array, contact: Float64Array, normal: Float64Array, surface: RagdollSurfaceQuery | undefined,
  floors: Float64Array, refresh: boolean, point: Point, o: number): void {
  const radius = RADII[o / 3]!;
  const x = p[o]!, y = p[o + 1]!, z = p[o + 2]!;
  if (surface?.resolveCollision !== undefined) {
    point[0] = x; point[1] = y; point[2] = z;
    const hit = surface.resolveCollision(point, radius);
    if (hit !== null && hit.depth > 0) {
      const [nx, ny, nz] = hit.normal;
      p[o] = x + nx * hit.depth;
      p[o + 1] = y + ny * hit.depth;
      p[o + 2] = z + nz * hit.depth;
      contact[o] = contact[o]! + nx * hit.depth;
      contact[o + 1] = contact[o + 1]! + ny * hit.depth;
      contact[o + 2] = contact[o + 2]! + nz * hit.depth;
      normal[o] = nx; normal[o + 1] = ny; normal[o + 2] = nz;
    }
  }
  const node = o / 3;
  if (surface !== undefined && refresh) floors[node] = surface.sampleGround(p[o]!, p[o + 1]!, p[o + 2]!) ?? -Infinity;
  const support = floors[node]! + radius;
  if (p[o + 2]! < support) {
    const dz = support - p[o + 2]!;
    p[o + 2] = support;
    contact[o + 2] = contact[o + 2]! + dz;
    normal[o] = 0; normal[o + 1] = 0; normal[o + 2] = 1;
  }
}

function friction(p: Float64Array, previous: Float64Array, contact: Float64Array, o: number): void {
  const x = contact[o]!, y = contact[o + 1]!, z = contact[o + 2]!;
  const push = Math.sqrt(x * x + y * y + z * z);
  if (push < 1e-7) return;
  const nx = x / push, ny = y / push, nz = z / push;
  const dx = p[o]! - previous[o]!, dy = p[o + 1]! - previous[o + 1]!, dz = p[o + 2]! - previous[o + 2]!;
  const normal = dx * nx + dy * ny + dz * nz;
  const tx = dx - normal * nx, ty = dy - normal * ny, tz = dz - normal * nz;
  const slip = Math.sqrt(tx * tx + ty * ty + tz * tz);
  const keep = slip === 0 ? 0 : Math.max(0, 1 - 0.72 * push / slip);
  const away = Math.max(0, normal - push);
  previous[o] = p[o]! - keep * tx - away * nx;
  previous[o + 1] = p[o + 1]! - keep * ty - away * ny;
  previous[o + 2] = p[o + 2]! - keep * tz - away * nz;
}

/** Bake a fixed 90-step trajectory. The live pose is frame zero, followed by the fall and contact response. */
export function simulateRagdoll(rig: RagdollRig, launch: RagdollLaunch): RagdollTrajectory {
  const p = Float64Array.from(launch.positions);
  const previous = p.slice();
  const contact = new Float64Array(WIDTH);
  const normal = new Float64Array(WIDTH);
  const floors = new Float64Array(rig.nodes.length).fill(launch.groundZ);
  const point: Point = [0, 0, 0];
  const origin: RagdollPoint = [p[0]!, p[1]!, p[2]!];
  const keyframes = new Float32Array((STEPS + 1) * WIDTH);
  const supportEdges = new Uint8Array(STEPS);
  const { forceBone, hitZone, velocity, impulse, surface } = launch;
  const previousFloors = surface === undefined ? null : new Float64Array(floors.length);
  const struck = forceBone === undefined ? -1 : rig.nodes.findIndex(({ bone, name }) =>
    typeof forceBone === 'number' ? bone === forceBone : name === forceBone.toLowerCase());
  const impact = struck >= 0 ? struck * 3 : hitZone === 'head' ? HEAD : hitZone === 'stomach' ? PELVIS : CHEST;
  // The live mesh can stand with part of a contact sphere below its foot
  // plane. Lift the whole launch pose so frame zero keeps the live limb shape.
  let lift = 0;
  for (let o = 0; o < WIDTH; o += 3) {
    const node = o / 3;
    if (surface !== undefined) floors[node] = surface.sampleGround(p[o]!, p[o + 1]!, p[o + 2]!) ?? -Infinity;
    lift = Math.max(lift, floors[node]! + RADII[node]! - p[o + 2]!);
  }
  for (let o = 2; o < WIDTH; o += 3) p[o] = p[o]! + lift;
  const yaw = launch.yaw * Math.PI / 180;
  const ix = Math.cos(yaw), iy = Math.sin(yaw);
  for (let o = 0; o < WIDTH; o += 3) {
    const spread = o === impact ? 1 : o === CHEST || o === PELVIS || o === NECK ? 0.32 : 0.13;
    // Lose the upright balance even on a stationary or vertical hit. The
    // contact response after launch decides where the limbs come to rest.
    const tip = (p[o + 2]! - origin[2]) * 0.65;
    previous[o] = p[o]! - (velocity[0] + spread * impulse[0] - tip * ix) * DT;
    previous[o + 1] = p[o + 1]! - (velocity[1] + spread * impulse[1] - tip * iy) * DT;
    previous[o + 2] = p[o + 2]! - (velocity[2] + spread * impulse[2]) * DT;
    collide(p, contact, normal, surface, floors, surface?.resolveCollision !== undefined, point, o);
  }

  let quiet = 0;
  for (let step = 0; step <= STEPS; step++) {
    if (step !== 0) {
      contact.fill(0);
      normal.fill(0);
      for (let o = 0; o < WIDTH; o += 3) {
        const x = p[o]!, y = p[o + 1]!, z = p[o + 2]!;
        p[o] = x + (x - previous[o]!) * 0.98;
        p[o + 1] = y + (y - previous[o + 1]!) * 0.98;
        p[o + 2] = z + (z - previous[o + 2]!) * 0.98 - GRAVITY;
        previous[o] = x; previous[o + 1] = y; previous[o + 2] = z;
      }
      for (let iteration = 0; iteration < ITERATIONS; iteration++) {
        // Resolve hinge direction before length, and project contacts last.
        if (iteration < 4) constrainHinges(p);
        for (const link of rig.distances) constrainDistance(p, normal, link);
        // Reuse support heights between projections and refresh at the final
        // positions so steps and slopes stay faithful to the map.
        const refresh = iteration === 0 || iteration === 3 || iteration === ITERATIONS - 1;
        for (let o = 0; o < WIDTH; o += 3) collide(p, contact, normal, surface, floors, refresh, point, o);
      }
      for (let o = 0; o < WIDTH; o += 3) friction(p, previous, contact, o);
    }
    for (let axis = 0; axis < WIDTH; axis++) keyframes[step * WIDTH + axis] = p[axis]! - origin[axis % 3]!;
    if (previousFloors !== null) {
      if (step > 0) {
        for (let j = 0; j < floors.length; j++) {
          const before = previousFloors[j]!, after = floors[j]!;
          if (Math.abs(before - after) <= 0.5) continue;
          const previousZ = origin[2] + keyframes[(step - 1) * WIDTH + j * 3 + 2]!;
          if (Math.min(previousZ, p[j * 3 + 2]!) < Math.max(before, after) + RADII[j]! - 0.5) {
            supportEdges[step - 1] = 1;
            break;
          }
        }
      }
      previousFloors.set(floors);
    }
    // Put the body to sleep after several loaded, nearly static frames.
    // Requiring separate torso and head contacts lets a wall or stairs still
    // support a naturally inclined body without freezing it during a fall.
    if (step < 30 || contact[PELVIS + 2]! <= 0 || contact[HEAD + 2]! <= 0) { quiet = 0; continue; }
    let slide = 0;
    for (let axis = 0; axis < WIDTH; axis++) slide = Math.max(slide, Math.abs(p[axis]! - previous[axis]!));
    quiet = slide < 0.14 ? quiet + 1 : 0;
    if (quiet < 5) continue;
    for (let tail = step + 1; tail <= STEPS; tail++) {
      keyframes.copyWithin(tail * WIDTH, step * WIDTH, (step + 1) * WIDTH);
    }
    break;
  }
  return { keyframes, origin, supportEdges };
}

/** O(1) lookup, with sub-frame interpolation independent of the playback direction. */
export function sampleRagdoll(trajectory: RagdollTrajectory, seconds: number, out: Float64Array): void {
  const phase = Math.max(0, Math.min(STEPS, seconds * RAGDOLL_HZ));
  const boundary = Math.round(phase);
  const frame = Math.abs(phase - boundary) < 1e-8 ? boundary : phase;
  const start = Math.floor(frame), end = Math.min(STEPS, start + 1);
  const mix = trajectory.supportEdges[start] === 1 ? 0 : frame - start;
  const { keyframes, origin } = trajectory;
  for (let axis = 0; axis < WIDTH; axis++) {
    const a = keyframes[start * WIDTH + axis]!;
    out[axis] = origin[axis % 3]! + a + (keyframes[end * WIDTH + axis]! - a) * mix;
  }
}
