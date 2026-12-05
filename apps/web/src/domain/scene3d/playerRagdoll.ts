/** Source units, Z up. Moving geometry is sampled at absolute replay ticks. */
export type RagdollPoint = readonly [number, number, number];
type Point = [number, number, number];
export interface RagdollContact {
  /** Unit normal pointing out of the solid. */
  readonly normal: RagdollPoint;
  readonly depth: number;
}

export interface RagdollSurfaceQuery {
  sampleGround(x: number, y: number, z: number, tick?: number): number | null;
  /** Sphere contact against map geometry, including stair risers, walls and slopes. */
  resolveCollision?(point: RagdollPoint, radius: number, tick?: number): RagdollContact | null;
}

export interface RagdollClock {
  readonly startTick: number;
  readonly tickRate: number;
}

export type RagdollHitZone = 'head' | 'chest' | 'stomach';
export const RAGDOLL_HZ = 60;
export const RAGDOLL_SECONDS = 1.5;
export const deathGripReleaseTick = (deathTick: number, tickRate: number) => deathTick + 0.04 * tickRate;
const STEPS = RAGDOLL_HZ * RAGDOLL_SECONDS;
const DT = 1 / RAGDOLL_HZ;
const ITERATIONS = 10;
const IMPACT_STEPS = 9;
const IMPACT_ITERATIONS = 14;
const REST_ITERATIONS = 32;
const MAX_IMPACT_SPEED = 145;
const CONTACT_SLOP = 0.00002;
/** Over-relax hard links to recover contact-induced length error. */
const LINK_RELAXATION = 1.3;
const CORPSE_CLEARANCE = 42;
const SUPPORT_STEP_HEIGHT = 16;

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

const LEG_SPREAD: Distance = { a: ANKLE_L, b: ANKLE_R, min: 0, max: 35, weight: 0.4 };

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
  readonly limbLimits: readonly Distance[];
  readonly restingLimits: readonly Distance[];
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
  const limbLimits: Distance[] = [];
  const restingLimits: Distance[] = [];
  const minimum = (a: number, b: number, min: number, weight: number): Distance => ({ a, b, min, max: Infinity, weight });
  // Chord limits constrain the angle without a trigonometric solve per step.
  for (const { a, joint, b, side } of HINGES) {
    const upper = length(a, joint), lower = length(joint, b);
    const chord = (angle: number) => Math.sqrt(upper * upper + lower * lower - 2 * upper * lower * Math.cos(angle * Math.PI / 180));
    limbLimits.push({ a, b, min: chord(36), max: upper + lower, weight: 0.75 });
    restingLimits.push(minimum(a, b, chord(side === 0 ? 115 : 80), 0.65));
  }
  limbLimits.push({ a: PELVIS, b: NECK, min: length(PELVIS, NECK) * 0.96, max: Infinity, weight: 0.85 });
  limbLimits.push({ a: CHEST, b: HEAD, min: length(CHEST, HEAD) * 0.87, max: Infinity, weight: 0.65 });
  // Bend before the hard links. Project shorter joints last because a small
  // contact correction is proportionally larger on those links.
  const distances = links.toSorted((a, b) => b.min - a.min);
  for (const [knee, ankle, hand] of [[KNEE_L, ANKLE_L, HAND_L], [KNEE_R, ANKLE_R, HAND_R]] as const) {
    restingLimits.push(minimum(CHEST, knee, length(CHEST, knee) * 0.78, 0.45),
      minimum(CHEST, ankle, length(CHEST, ankle) * 0.82, 0.45), minimum(CHEST, hand, 15, 0.45));
  }
  restingLimits.push(minimum(ANKLE_L, ANKLE_R, 13, 0.55), minimum(HAND_L, HAND_R, 17, 0.45));
  return { nodes, distances, limbLimits, restingLimits };
}

/** Native CS2 force magnitudes are about 20–35k. Convert to a velocity change at the struck joint. */
export function ragdollImpact(force: RagdollPoint, directionOnly: boolean, strength: number): RagdollPoint {
  const scale = Math.min(directionOnly ? strength : 0.0048, MAX_IMPACT_SPEED / Math.hypot(...force));
  return [force[0] * scale, force[1] * scale, force[2] * scale];
}

export interface SettledCorpse {
  readonly points: Float64Array;
  /** Local age at which the earlier body becomes a static obstacle. */
  readonly activeAfter: number;
}

export interface RagdollLaunch {
  /** World-space joint centres in rig order. */
  readonly positions: ArrayLike<number>;
  readonly yaw: number;
  readonly velocity: RagdollPoint;
  /** Velocity change on impact, in Source units/s. */
  readonly impulse: RagdollPoint;
  readonly nativeImpact?: boolean | undefined;
  readonly hitZone?: RagdollHitZone | undefined;
  readonly forceBone?: string | number | undefined;
  readonly groundZ: number;
  readonly surface?: RagdollSurfaceQuery | undefined;
  readonly clock?: RagdollClock | undefined;
  readonly settledCorpses?: readonly SettledCorpse[] | undefined;
}

export interface RagdollTrajectory {
  readonly keyframes: Float32Array;
  /** Cached relative to the launch pelvis in XY and the launch floor in Z. */
  readonly origin: RagdollPoint;
  /** Across a support edge, hold the last valid pose until the next step. */
  readonly supportEdges: Uint8Array;
  readonly settledAt: number;
}

const bakedStep = (step: number) => step <= IMPACT_STEPS * 2 ? step / 2 : step - IMPACT_STEPS;

function constrainDistance(p: Float64Array, normal: Float64Array, { a, b, min, max, weight }: Distance, mix = 1): void {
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
  const k = mix * weight * error / (length * Math.max(0.2, response));
  p[a] = p[a]! + (x - anx * anIn) * k * ma;
  p[a + 1] = p[a + 1]! + (y - any * anIn) * k * ma;
  p[a + 2] = p[a + 2]! + (z - anz * anIn) * k * ma;
  p[b] = p[b]! - (x - bnx * bnIn) * k * mb;
  p[b + 1] = p[b + 1]! - (y - bny * bnIn) * k * mb;
  p[b + 2] = p[b + 2]! - (z - bnz * bnIn) * k * mb;
}

function separateCorpse(p: Float64Array, previous: Float64Array, { points }: SettledCorpse, fallbackX: number, fallbackY: number): void {
  const vx = points[CHEST]! - points[PELVIS]!, vy = points[CHEST + 1]! - points[PELVIS + 1]!;
  const length2 = vx * vx + vy * vy;
  let closest = CORPSE_CLEARANCE;
  let awayX = 0, awayY = 0;
  for (let i = 0; i <= 2; i++) {
    const mix = i / 2;
    const x = p[PELVIS]! + (p[CHEST]! - p[PELVIS]!) * mix - points[PELVIS]!;
    const y = p[PELVIS + 1]! + (p[CHEST + 1]! - p[PELVIS + 1]!) * mix - points[PELVIS + 1]!;
    const t = length2 < 1e-6 ? 0 : Math.max(0, Math.min(1, (x * vx + y * vy) / length2));
    const z = p[PELVIS + 2]! + (p[CHEST + 2]! - p[PELVIS + 2]!) * mix;
    const otherZ = points[PELVIS + 2]! + (points[CHEST + 2]! - points[PELVIS + 2]!) * t;
    if (Math.abs(z - otherZ) > 14) continue;
    const dx = x - vx * t, dy = y - vy * t;
    const overlap = Math.hypot(dx, dy);
    if (overlap >= closest) continue;
    closest = overlap;
    awayX = overlap < 1e-6 ? fallbackX : dx / overlap;
    awayY = overlap < 1e-6 ? fallbackY : dy / overlap;
  }
  if (closest === CORPSE_CLEARANCE) return;
  const push = Math.min(0.65, CORPSE_CLEARANCE - closest);
  const moveX = awayX * push, moveY = awayY * push;
  // Depenetration moves the pose without adding kinetic energy.
  for (let o = 0; o < WIDTH; o += 3) {
    p[o] = p[o]! + moveX; p[o + 1] = p[o + 1]! + moveY;
    previous[o] = previous[o]! + moveX; previous[o + 1] = previous[o + 1]! + moveY;
  }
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
  floors: Float64Array, floorAnchors: Float64Array, query: boolean, refresh: boolean, point: Point, o: number, tick?: number): void {
  const radius = RADII[o / 3]!;
  const node = o / 3;
  const anchor = floorAnchors[node]!;
  if (surface !== undefined && refresh && p[o + 2]! <= anchor + radius + SUPPORT_STEP_HEIGHT) {
    // Stay on the launch floor or its adjoining steps. The query height
    // follows each node so a high arm cannot acquire an overhead landing.
    const probe = Math.max(anchor, Math.min(p[o + 2]!, anchor + SUPPORT_STEP_HEIGHT));
    const height = surface.sampleGround(p[o]!, p[o + 1]!, probe, tick);
    floors[node] = height ?? -Infinity;
    if (height !== null) floorAnchors[node] = height;
  }
  const support = floors[node]! + radius + CONTACT_SLOP;
  if (p[o + 2]! < support) {
    const dz = support - p[o + 2]!;
    p[o + 2] = support;
    contact[o + 2] = contact[o + 2]! + dz;
    normal[o] = 0; normal[o + 1] = 0; normal[o + 2] = 1;
  }
  if (!query || surface?.resolveCollision === undefined) return;
  const passes = refresh ? 4 : 1;
  for (let pass = 0; pass < passes; pass++) {
    const x = p[o]!, y = p[o + 1]!, z = p[o + 2]!;
    point[0] = x; point[1] = y; point[2] = z;
    const hit = surface.resolveCollision(point, radius, tick);
    if (hit === null || hit.depth <= 0) break;
    const { normal: [nx, ny, nz], depth } = hit;
    p[o] = x + nx * (depth + CONTACT_SLOP);
    p[o + 1] = y + ny * (depth + CONTACT_SLOP);
    p[o + 2] = z + nz * (depth + CONTACT_SLOP);
    contact[o] = contact[o]! + nx * depth;
    contact[o + 1] = contact[o + 1]! + ny * depth;
    contact[o + 2] = contact[o + 2]! + nz * depth;
    normal[o] = nx; normal[o + 1] = ny; normal[o + 2] = nz;
    if (refresh && (nx !== 0 || ny !== 0) && p[o + 2]! <= anchor + radius + SUPPORT_STEP_HEIGHT) {
      const height = surface.sampleGround(p[o], p[o + 1]!, Math.max(anchor, Math.min(p[o + 2]!, anchor + SUPPORT_STEP_HEIGHT)), tick);
      floors[node] = height ?? -Infinity;
      if (height !== null) {
        floorAnchors[node] = height;
        const dz = height + radius + CONTACT_SLOP - p[o + 2]!;
        if (dz > 0) {
          p[o + 2] = p[o + 2]! + dz;
          contact[o + 2] = contact[o + 2]! + dz;
        }
      }
    }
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

/** Bake the impact at 120 Hz, then continue the fall at 60 Hz. */
export function simulateRagdoll(rig: RagdollRig, launch: RagdollLaunch): RagdollTrajectory {
  const p = Float64Array.from(launch.positions);
  const previous = p.slice();
  const contact = new Float64Array(WIDTH);
  const normal = new Float64Array(WIDTH);
  const floors = new Float64Array(rig.nodes.length).fill(launch.groundZ);
  const feet = Math.min(p[ANKLE_L + 2]!, p[ANKLE_R + 2]!);
  const launchFloorProbe = Math.max(launch.groundZ, feet);
  const floorAnchors = new Float64Array(rig.nodes.length).fill(launchFloorProbe);
  const point: Point = [0, 0, 0];
  const pelvisZ = p[2]!;
  const origin: RagdollPoint = [p[0]!, p[1]!, launch.groundZ];
  const bakedSteps = STEPS + IMPACT_STEPS;
  const keyframes = new Float32Array((bakedSteps + 1) * WIDTH);
  const supportEdges = new Uint8Array(bakedSteps);
  const { forceBone, hitZone, velocity, impulse, surface, clock, nativeImpact, settledCorpses = [] } = launch;
  let tick = clock?.startTick;
  const previousFloors = surface === undefined ? null : new Float64Array(floors.length);
  const struck = forceBone === undefined ? -1 : rig.nodes.findIndex(({ bone, name }) =>
    typeof forceBone === 'number' ? bone === forceBone : name === forceBone.toLowerCase());
  const impact = struck >= 0 ? struck * 3 : hitZone === 'head' ? HEAD : hitZone === 'stomach' ? PELVIS : CHEST;
  // The live mesh can stand with part of a contact sphere below its foot
  // plane. Lift the whole launch pose so frame zero keeps the live limb shape.
  let lift = 0;
  for (let o = 0; o < WIDTH; o += 3) {
    const node = o / 3;
    if (surface !== undefined) {
      const height = surface.sampleGround(p[o]!, p[o + 1]!, Math.min(p[o + 2]!, launchFloorProbe + SUPPORT_STEP_HEIGHT), tick);
      floors[node] = height ?? -Infinity;
      if (height !== null) floorAnchors[node] = height;
    }
    lift = Math.max(lift, floors[node]! + RADII[node]! - p[o + 2]!);
  }
  for (let o = 2; o < WIDTH; o += 3) p[o] = p[o]! + lift;
  const yaw = launch.yaw * Math.PI / 180;
  const ix = Math.cos(yaw), iy = Math.sin(yaw);
  const horizontalForce = Math.hypot(impulse[0], impulse[1]);
  const fx = horizontalForce === 0 ? 0 : impulse[0] / horizontalForce;
  const fy = horizontalForce === 0 ? 0 : impulse[1] / horizontalForce;
  // The packet's locomotion velocity can point straight into the hit. The
  // collapse sheds most of that motion into the floor, retaining tangential momentum.
  const opposed = nativeImpact && feet <= launch.groundZ + 12 ? Math.min(0, velocity[0] * fx + velocity[1] * fy) * 0.8 : 0;
  for (let o = 0; o < WIDTH; o += 3) {
    const torso = o === CHEST || o === PELVIS || o === NECK;
    const spread = o === impact ? 1 : nativeImpact ? torso ? 0.64 : 0.40 : torso ? 0.32 : 0.13;
    // Lose the upright balance even on a stationary or vertical hit. The
    // contact response after launch decides where the limbs come to rest.
    const tip = (p[o + 2]! - pelvisZ) * 0.65;
    previous[o] = p[o]! - (velocity[0] - opposed * fx + spread * impulse[0] - tip * ix) * (DT / 2);
    previous[o + 1] = p[o + 1]! - (velocity[1] - opposed * fy + spread * impulse[1] - tip * iy) * (DT / 2);
    previous[o + 2] = p[o + 2]! - (velocity[2] + spread * impulse[2]) * (DT / 2);
    collide(p, contact, normal, surface, floors, floorAnchors, true, false, point, o, tick);
  }

  let quiet = 0;
  let settledAt = RAGDOLL_SECONDS;
  let lastStep = bakedSteps;
  for (let step = 0; step <= bakedSteps; step++) {
    const age = bakedStep(step) * DT;
    if (clock !== undefined) tick = clock.startTick + age * clock.tickRate;
    if (step !== 0) {
      const impact = step <= IMPACT_STEPS * 2;
      const dt = impact ? DT / 2 : DT;
      const damping = (impact ? Math.sqrt(0.98) : 0.98) * (step === IMPACT_STEPS * 2 + 1 ? 2 : 1);
      const iterations = step <= 2 ? IMPACT_ITERATIONS : ITERATIONS;
      const relax = Math.max(0, Math.min(1, (age - 0.04) / 0.30));
      const groundedTorso = p[PELVIS + 2]! <= floors[PELVIS / 3]! + 8 && p[CHEST + 2]! <= floors[CHEST / 3]! + 8
        && p[HEAD + 2]! <= floors[HEAD / 3]! + 6.5 && floors.every((floor) => Math.abs(floor - floors[PELVIS / 3]!) < 0.25);
      contact.fill(0);
      normal.fill(0);
      for (let o = 0; o < WIDTH; o += 3) {
        const x = p[o]!, y = p[o + 1]!, z = p[o + 2]!;
        p[o] = x + (x - previous[o]!) * damping;
        p[o + 1] = y + (y - previous[o + 1]!) * damping;
        p[o + 2] = z + (z - previous[o + 2]!) * damping - 800 * dt * dt;
        previous[o] = x; previous[o + 1] = y; previous[o + 2] = z;
      }
      for (let iteration = 0; iteration < iterations; iteration++) {
        // Resolve hinge direction before length, and project contacts last.
        if (iteration < 4) {
          constrainHinges(p);
          if (relax > 0) for (const limit of rig.restingLimits) constrainDistance(p, normal, limit, relax);
          for (const limit of rig.limbLimits) constrainDistance(p, normal, limit);
        }
        // Limit resting splay on level ground. On uneven support, let each
        // foot find its own contact without pulling it off a step.
        if (groundedTorso) {
          const excess = distance(p, ANKLE_L, ANKLE_R) - LEG_SPREAD.max;
          if (excess > 0) constrainDistance(p, normal, LEG_SPREAD, Math.min(1, 0.4 / excess));
        }
        for (const link of rig.distances) constrainDistance(p, normal, link);
        if (age >= 0.32) for (const body of settledCorpses) {
          if (age >= body.activeAfter) separateCorpse(p, previous, body, -ix, -iy);
        }
        // Reuse support heights between projections and refresh at the final
        // positions so steps and slopes stay faithful to the map.
        const last = iteration === iterations - 1;
        for (let o = 0; o < WIDTH; o += 3) collide(p, contact, normal, surface, floors, floorAnchors, iteration === 0 || last, last, point, o, tick);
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
    if (age < 0.5 || contact[PELVIS + 2]! <= 0 || contact[HEAD + 2]! <= 0) { quiet = 0; continue; }
    let slide = 0;
    for (let axis = 0; axis < WIDTH; axis++) slide = Math.max(slide, Math.abs(p[axis]! - previous[axis]!));
    quiet = slide < 0.14 ? quiet + 1 : 0;
    if (quiet < 5 || settledCorpses.some((body) => age < body.activeAfter)) continue;
    settledAt = age;
    lastStep = step;
    break;
  }
  // Once the body is supported, release the soft posture constraints and
  // finish the hard links against its final contacts before holding the pose.
  const level = floors.every((floor) => Math.abs(floor - floors[PELVIS / 3]!) < 0.25);
  for (let iteration = 0; iteration < REST_ITERATIONS; iteration++) {
    if (iteration < REST_ITERATIONS / 2) {
      for (const limit of rig.restingLimits) constrainDistance(p, normal, limit);
      if (level) constrainDistance(p, normal, LEG_SPREAD);
    }
    for (const link of rig.distances) constrainDistance(p, normal, link);
    const last = iteration === REST_ITERATIONS - 1;
    for (let o = 0; o < WIDTH; o += 3) {
      collide(p, contact, normal, surface, floors, floorAnchors, last, last, point, o, tick);
    }
  }
  for (let axis = 0; axis < WIDTH; axis++) keyframes[lastStep * WIDTH + axis] = p[axis]! - origin[axis % 3]!;
  for (let tail = lastStep + 1; tail <= bakedSteps; tail++) {
    keyframes.copyWithin(tail * WIDTH, lastStep * WIDTH, (lastStep + 1) * WIDTH);
  }
  return { keyframes, origin, supportEdges, settledAt };
}

/** O(1) lookup, with sub-frame interpolation independent of the playback direction. */
export function sampleRagdoll(trajectory: RagdollTrajectory, seconds: number, out: Float64Array): void {
  const age = Math.max(0, Math.min(STEPS, seconds * RAGDOLL_HZ));
  const phase = age + Math.min(age, IMPACT_STEPS);
  const boundary = Math.round(phase);
  const frame = Math.abs(phase - boundary) < 1e-8 ? boundary : phase;
  const start = Math.floor(frame), end = Math.min(STEPS + IMPACT_STEPS, start + 1);
  const mix = trajectory.supportEdges[start] === 1 ? 0 : frame - start;
  const { keyframes, origin } = trajectory;
  for (let axis = 0; axis < WIDTH; axis++) {
    const a = keyframes[start * WIDTH + axis]!;
    out[axis] = origin[axis % 3]! + a + (keyframes[end * WIDTH + axis]! - a) * mix;
  }
}
