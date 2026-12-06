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

const RAGDOLL_CONFIG = {
  hz: RAGDOLL_HZ,
  seconds: RAGDOLL_SECONDS,
  steps: RAGDOLL_HZ * RAGDOLL_SECONDS,
  dt: 1 / RAGDOLL_HZ,
  deathGripReleaseSeconds: 0.04,
  gravity: 800,
  solver: {
    iterations: 10,
    impactSteps: 9,
    impactIterations: 14,
    impactIterationStepThreshold: 2,
    hingeIterations: 4,
    restIterations: 32,
    collisionRefreshPasses: 4,
    minResponseWeight: 0.2,
    /** Over-relax hard links to recover contact-induced length error. */
    linkRelaxation: 1.3,
    contactSlop: 0.00002,
    linearDamping: 0.98,
    frictionCoefficient: 0.72,
    distanceEpsilon: 1e-6,
    frictionPushEpsilon: 1e-7,
    phaseSnapEpsilon: 1e-8,
  },
  impact: {
    maxSpeed: 145,
    nativeForceScale: 0.0048,
    groundedFootTolerance: 12,
    opposedVelocityDamp: 0.8,
    tipFactor: 0.65,
    nativeTorsoSpread: 0.64,
    nativeLimbSpread: 0.40,
    fallbackTorsoSpread: 0.32,
    fallbackLimbSpread: 0.13,
  },
  limits: {
    hingeMinAngleDeg: 36,
    hingeWeight: 0.75,
    kneeRestAngleDeg: 115,
    elbowRestAngleDeg: 80,
    hingeRestWeight: 0.65,
    pelvisNeckRatio: 0.96,
    pelvisNeckWeight: 0.85,
    chestHeadRatio: 0.87,
    chestHeadWeight: 0.65,
    chestKneeRatio: 0.78,
    chestAnkleRatio: 0.82,
    chestHandMin: 15,
    chestLimbWeight: 0.45,
    ankleSpreadMin: 13,
    ankleSpreadWeight: 0.55,
    handSpreadMin: 17,
    handSpreadWeight: 0.45,
    legSpreadMax: 35,
    legSpreadWeight: 0.4,
    kneeHingeCorrection: 0.85,
    elbowHingeCorrection: 0.45,
    hingeCorrectionMax: 2,
    hingeNormalSqMin: 0.06,
    elbowSideBias: 0.7,
  },
  corpse: {
    clearance: 42,
    verticalBand: 14,
    maxPushPerIteration: 0.65,
    separateAfterSeconds: 0.32,
  },
  ground: {
    supportStepHeight: 16,
    torsoClearance: 8,
    headClearance: 6.5,
    levelFloorTolerance: 0.25,
    supportEdgeStepTolerance: 0.5,
  },
  relax: {
    startSeconds: 0.04,
    durationSeconds: 0.30,
  },
  sleep: {
    minAgeSeconds: 0.5,
    maxSlidePerStep: 0.14,
    requiredQuietFrames: 5,
  },
} as const;

export const deathGripReleaseTick = (deathTick: number, tickRate: number) =>
  deathTick + RAGDOLL_CONFIG.deathGripReleaseSeconds * tickRate;

// Offsets in the position arrays, in skeleton order. The spine/shoulder and
// pelvis/hip triangles carry roll for the skinned torso.
const NODE_OFFSET = {
  pelvis: 0,
  chest: 3,
  neck: 6,
  head: 9,
  shoulderL: 12,
  elbowL: 15,
  handL: 18,
  shoulderR: 21,
  elbowR: 24,
  handR: 27,
  hipL: 30,
  kneeL: 33,
  ankleL: 36,
  hipR: 39,
  kneeR: 42,
  ankleR: 45,
} as const;
const WIDTH = 48;
const RAGDOLL_BONE_NAMES = [
  'pelvis', 'spine_2', 'neck_0', 'head_0',
  'arm_upper_l', 'arm_lower_l', 'hand_l', 'arm_upper_r', 'arm_lower_r', 'hand_r',
  'leg_upper_l', 'leg_lower_l', 'ankle_l', 'leg_upper_r', 'leg_lower_r', 'ankle_r',
] as const;
const RADII = [7, 7, 4, 5.5, 5.5, 4, 3.5, 5.5, 4, 3.5, 6, 4.5, 4.5, 6, 4.5, 4.5] as const;
const INV_MASS = [0.35, 0.35, 1, 0.7, 0.7, 1, 1.6, 0.7, 1, 1.6, 0.55, 0.8, 1.2, 0.55, 0.8, 1.2] as const;
const LINKS = [
  [NODE_OFFSET.pelvis, NODE_OFFSET.chest], [NODE_OFFSET.chest, NODE_OFFSET.neck], [NODE_OFFSET.neck, NODE_OFFSET.head],
  [NODE_OFFSET.neck, NODE_OFFSET.shoulderL], [NODE_OFFSET.neck, NODE_OFFSET.shoulderR],
  [NODE_OFFSET.chest, NODE_OFFSET.shoulderL], [NODE_OFFSET.chest, NODE_OFFSET.shoulderR],
  [NODE_OFFSET.shoulderL, NODE_OFFSET.shoulderR],
  [NODE_OFFSET.shoulderL, NODE_OFFSET.elbowL], [NODE_OFFSET.elbowL, NODE_OFFSET.handL],
  [NODE_OFFSET.shoulderR, NODE_OFFSET.elbowR], [NODE_OFFSET.elbowR, NODE_OFFSET.handR],
  [NODE_OFFSET.pelvis, NODE_OFFSET.hipL], [NODE_OFFSET.pelvis, NODE_OFFSET.hipR],
  [NODE_OFFSET.hipL, NODE_OFFSET.hipR], [NODE_OFFSET.chest, NODE_OFFSET.hipL], [NODE_OFFSET.chest, NODE_OFFSET.hipR],
  [NODE_OFFSET.hipL, NODE_OFFSET.kneeL], [NODE_OFFSET.kneeL, NODE_OFFSET.ankleL],
  [NODE_OFFSET.hipR, NODE_OFFSET.kneeR], [NODE_OFFSET.kneeR, NODE_OFFSET.ankleR],
] as const;

interface Distance {
  readonly a: number;
  readonly b: number;
  readonly min: number;
  readonly max: number;
  readonly weight: number;
}

const LEG_SPREAD: Distance = {
  a: NODE_OFFSET.ankleL,
  b: NODE_OFFSET.ankleR,
  min: 0,
  max: RAGDOLL_CONFIG.limits.legSpreadMax,
  weight: RAGDOLL_CONFIG.limits.legSpreadWeight,
};

interface Hinge {
  readonly a: number;
  readonly joint: number;
  readonly b: number;
  readonly side: number;
}

const HINGES: readonly Hinge[] = [
  { a: NODE_OFFSET.hipL, joint: NODE_OFFSET.kneeL, b: NODE_OFFSET.ankleL, side: 0 },
  { a: NODE_OFFSET.hipR, joint: NODE_OFFSET.kneeR, b: NODE_OFFSET.ankleR, side: 0 },
  { a: NODE_OFFSET.shoulderL, joint: NODE_OFFSET.elbowL, b: NODE_OFFSET.handL, side: RAGDOLL_CONFIG.limits.elbowSideBias },
  { a: NODE_OFFSET.shoulderR, joint: NODE_OFFSET.elbowR, b: NODE_OFFSET.handR, side: -RAGDOLL_CONFIG.limits.elbowSideBias },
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
  const bones = RAGDOLL_BONE_NAMES.map((name) => names.get(name) ?? -1);
  if (bones.includes(-1)) return null;
  const nodes = bones.map((bone, i) => ({ bone, name: RAGDOLL_BONE_NAMES[i]!, radius: RADII[i]! }));
  const length = (a: number, b: number) => distance(bind, bones[a / 3]! * 3, bones[b / 3]! * 3);
  const { limits, solver } = RAGDOLL_CONFIG;
  const links: Distance[] = LINKS.map(([a, b]) => {
    const rest = length(a, b);
    return { a, b, min: rest, max: rest, weight: solver.linkRelaxation };
  });
  const limbLimits: Distance[] = [];
  const restingLimits: Distance[] = [];
  const minimum = (a: number, b: number, min: number, weight: number): Distance => ({ a, b, min, max: Infinity, weight });
  // Chord limits constrain the angle without a trigonometric solve per step.
  for (const { a, joint, b, side } of HINGES) {
    const upper = length(a, joint), lower = length(joint, b);
    const chord = (angle: number) => Math.sqrt(upper * upper + lower * lower - 2 * upper * lower * Math.cos(angle * Math.PI / 180));
    limbLimits.push({ a, b, min: chord(limits.hingeMinAngleDeg), max: upper + lower, weight: limits.hingeWeight });
    restingLimits.push(minimum(a, b, chord(side === 0 ? limits.kneeRestAngleDeg : limits.elbowRestAngleDeg), limits.hingeRestWeight));
  }
  limbLimits.push({
    a: NODE_OFFSET.pelvis,
    b: NODE_OFFSET.neck,
    min: length(NODE_OFFSET.pelvis, NODE_OFFSET.neck) * limits.pelvisNeckRatio,
    max: Infinity,
    weight: limits.pelvisNeckWeight,
  });
  limbLimits.push({
    a: NODE_OFFSET.chest,
    b: NODE_OFFSET.head,
    min: length(NODE_OFFSET.chest, NODE_OFFSET.head) * limits.chestHeadRatio,
    max: Infinity,
    weight: limits.chestHeadWeight,
  });
  // Bend before the hard links. Project shorter joints last because a small
  // contact correction is proportionally larger on those links.
  const distances = links.toSorted((a, b) => b.min - a.min);
  const limbTriples = [
    [NODE_OFFSET.kneeL, NODE_OFFSET.ankleL, NODE_OFFSET.handL],
    [NODE_OFFSET.kneeR, NODE_OFFSET.ankleR, NODE_OFFSET.handR],
  ] as const;
  for (const [knee, ankle, hand] of limbTriples) {
    restingLimits.push(
      minimum(NODE_OFFSET.chest, knee, length(NODE_OFFSET.chest, knee) * limits.chestKneeRatio, limits.chestLimbWeight),
      minimum(NODE_OFFSET.chest, ankle, length(NODE_OFFSET.chest, ankle) * limits.chestAnkleRatio, limits.chestLimbWeight),
      minimum(NODE_OFFSET.chest, hand, limits.chestHandMin, limits.chestLimbWeight),
    );
  }
  restingLimits.push(
    minimum(NODE_OFFSET.ankleL, NODE_OFFSET.ankleR, limits.ankleSpreadMin, limits.ankleSpreadWeight),
    minimum(NODE_OFFSET.handL, NODE_OFFSET.handR, limits.handSpreadMin, limits.handSpreadWeight),
  );
  return { nodes, distances, limbLimits, restingLimits };
}

/** Native CS2 force magnitudes are about 20–35k. Convert to a velocity change at the struck joint. */
export function ragdollImpact(force: RagdollPoint, directionOnly: boolean, strength: number): RagdollPoint {
  const { nativeForceScale, maxSpeed } = RAGDOLL_CONFIG.impact;
  const scale = Math.min(directionOnly ? strength : nativeForceScale, maxSpeed / Math.hypot(...force));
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

const bakedStep = (step: number) =>
  step <= RAGDOLL_CONFIG.solver.impactSteps * 2 ? step / 2 : step - RAGDOLL_CONFIG.solver.impactSteps;

function constrainDistance(p: Float64Array, normal: Float64Array, { a, b, min, max, weight }: Distance, mix = 1): void {
  const x = p[b]! - p[a]!, y = p[b + 1]! - p[a + 1]!, z = p[b + 2]! - p[a + 2]!;
  const length = Math.sqrt(x * x + y * y + z * z);
  const target = length < min ? min : length > max ? max : length;
  if (target === length || length < RAGDOLL_CONFIG.solver.distanceEpsilon) return;
  const ma = INV_MASS[a / 3]!, mb = INV_MASS[b / 3]!;
  const error = length - target;
  const anx = normal[a]!, any = normal[a + 1]!, anz = normal[a + 2]!;
  const bnx = normal[b]!, bny = normal[b + 1]!, bnz = normal[b + 2]!;
  const an = x * anx + y * any + z * anz, bn = x * bnx + y * bny + z * bnz;
  // A supported joint has zero inverse mass in the inward contact direction.
  const anIn = an * error < 0 ? an : 0, bnIn = bn * error > 0 ? bn : 0;
  const response = ma + mb - (ma * anIn * anIn + mb * bnIn * bnIn) / (length * length);
  const k = mix * weight * error / (length * Math.max(RAGDOLL_CONFIG.solver.minResponseWeight, response));
  p[a] = p[a]! + (x - anx * anIn) * k * ma;
  p[a + 1] = p[a + 1]! + (y - any * anIn) * k * ma;
  p[a + 2] = p[a + 2]! + (z - anz * anIn) * k * ma;
  p[b] = p[b]! - (x - bnx * bnIn) * k * mb;
  p[b + 1] = p[b + 1]! - (y - bny * bnIn) * k * mb;
  p[b + 2] = p[b + 2]! - (z - bnz * bnIn) * k * mb;
}

function separateCorpse(p: Float64Array, previous: Float64Array, { points }: SettledCorpse, fallbackX: number, fallbackY: number): void {
  const { clearance, verticalBand, maxPushPerIteration } = RAGDOLL_CONFIG.corpse;
  const { distanceEpsilon } = RAGDOLL_CONFIG.solver;
  const vx = points[NODE_OFFSET.chest]! - points[NODE_OFFSET.pelvis]!;
  const vy = points[NODE_OFFSET.chest + 1]! - points[NODE_OFFSET.pelvis + 1]!;
  const length2 = vx * vx + vy * vy;
  let closest: number = clearance;
  let awayX = 0, awayY = 0;
  for (let i = 0; i <= 2; i++) {
    const mix = i / 2;
    const x = p[NODE_OFFSET.pelvis]! + (p[NODE_OFFSET.chest]! - p[NODE_OFFSET.pelvis]!) * mix - points[NODE_OFFSET.pelvis]!;
    const y = p[NODE_OFFSET.pelvis + 1]! + (p[NODE_OFFSET.chest + 1]! - p[NODE_OFFSET.pelvis + 1]!) * mix - points[NODE_OFFSET.pelvis + 1]!;
    const t = length2 < distanceEpsilon ? 0 : Math.max(0, Math.min(1, (x * vx + y * vy) / length2));
    const z = p[NODE_OFFSET.pelvis + 2]! + (p[NODE_OFFSET.chest + 2]! - p[NODE_OFFSET.pelvis + 2]!) * mix;
    const otherZ = points[NODE_OFFSET.pelvis + 2]! + (points[NODE_OFFSET.chest + 2]! - points[NODE_OFFSET.pelvis + 2]!) * t;
    if (Math.abs(z - otherZ) > verticalBand) continue;
    const dx = x - vx * t, dy = y - vy * t;
    const overlap = Math.hypot(dx, dy);
    if (overlap >= closest) continue;
    closest = overlap;
    awayX = overlap < distanceEpsilon ? fallbackX : dx / overlap;
    awayY = overlap < distanceEpsilon ? fallbackY : dy / overlap;
  }
  if (closest === clearance) return;
  const push = Math.min(maxPushPerIteration, clearance - closest);
  const moveX = awayX * push, moveY = awayY * push;
  // Depenetration moves the pose without adding kinetic energy.
  for (let o = 0; o < WIDTH; o += 3) {
    p[o] = p[o]! + moveX; p[o + 1] = p[o + 1]! + moveY;
    previous[o] = previous[o]! + moveX; previous[o + 1] = previous[o + 1]! + moveY;
  }
}

function constrainHinges(p: Float64Array): void {
  const { distanceEpsilon } = RAGDOLL_CONFIG.solver;
  const { hingeNormalSqMin, hingeCorrectionMax, kneeHingeCorrection, elbowHingeCorrection } = RAGDOLL_CONFIG.limits;
  const ux = p[NODE_OFFSET.chest]! - p[NODE_OFFSET.pelvis]!;
  const uy = p[NODE_OFFSET.chest + 1]! - p[NODE_OFFSET.pelvis + 1]!;
  const uz = p[NODE_OFFSET.chest + 2]! - p[NODE_OFFSET.pelvis + 2]!;
  const lx = p[NODE_OFFSET.hipL]! - p[NODE_OFFSET.hipR]!;
  const ly = p[NODE_OFFSET.hipL + 1]! - p[NODE_OFFSET.hipR + 1]!;
  const lz = p[NODE_OFFSET.hipL + 2]! - p[NODE_OFFSET.hipR + 2]!;
  const fx = ly * uz - lz * uy, fy = lz * ux - lx * uz, fz = lx * uy - ly * ux;
  const forward = Math.sqrt(fx * fx + fy * fy + fz * fz);
  const lateral = Math.sqrt(lx * lx + ly * ly + lz * lz);
  if (forward < distanceEpsilon || lateral < distanceEpsilon) return;
  for (const { a, joint, b, side } of HINGES) {
    const dx = p[b]! - p[a]!, dy = p[b + 1]! - p[a + 1]!, dz = p[b + 2]! - p[a + 2]!;
    // Elbows bend with the hand coming in front of the torso, knees with
    // the ankle coming behind it. Project the hinge direction off the chord.
    const reverse = side === 0 ? 1 : -1;
    let x = reverse * fx / forward + side * lx / lateral;
    let y = reverse * fy / forward + side * ly / lateral;
    let z = reverse * fz / forward + side * lz / lateral;
    const chord2 = dx * dx + dy * dy + dz * dz;
    if (chord2 < distanceEpsilon) continue;
    const along = (x * dx + y * dy + z * dz) / chord2;
    x -= along * dx; y -= along * dy; z -= along * dz;
    const norm2 = x * x + y * y + z * z;
    const bend = (p[joint]! - p[a]!) * x + (p[joint + 1]! - p[a + 1]!) * y + (p[joint + 2]! - p[a + 2]!) * z;
    if (bend >= 0 || norm2 < hingeNormalSqMin) continue;
    const amount = Math.min(hingeCorrectionMax, -bend / norm2) * (side === 0 ? kneeHingeCorrection : elbowHingeCorrection);
    p[joint] = p[joint]! + x * amount;
    p[joint + 1] = p[joint + 1]! + y * amount;
    p[joint + 2] = p[joint + 2]! + z * amount;
  }
}

function collide(p: Float64Array, contact: Float64Array, normal: Float64Array, surface: RagdollSurfaceQuery | undefined,
  floors: Float64Array, floorAnchors: Float64Array, query: boolean, refresh: boolean, point: Point, o: number, tick?: number): void {
  const { contactSlop, collisionRefreshPasses } = RAGDOLL_CONFIG.solver;
  const { supportStepHeight } = RAGDOLL_CONFIG.ground;
  const radius = RADII[o / 3]!;
  const node = o / 3;
  const anchor = floorAnchors[node]!;
  if (surface !== undefined && refresh && p[o + 2]! <= anchor + radius + supportStepHeight) {
    // Stay on the launch floor or its adjoining steps. The query height
    // follows each node so a high arm cannot acquire an overhead landing.
    const probe = Math.max(anchor, Math.min(p[o + 2]!, anchor + supportStepHeight));
    const height = surface.sampleGround(p[o]!, p[o + 1]!, probe, tick);
    floors[node] = height ?? -Infinity;
    if (height !== null) floorAnchors[node] = height;
  }
  const support = floors[node]! + radius + contactSlop;
  if (p[o + 2]! < support) {
    const dz = support - p[o + 2]!;
    p[o + 2] = support;
    contact[o + 2] = contact[o + 2]! + dz;
    normal[o] = 0; normal[o + 1] = 0; normal[o + 2] = 1;
  }
  if (!query || surface?.resolveCollision === undefined) return;
  const passes = refresh ? collisionRefreshPasses : 1;
  for (let pass = 0; pass < passes; pass++) {
    const x = p[o]!, y = p[o + 1]!, z = p[o + 2]!;
    point[0] = x; point[1] = y; point[2] = z;
    const hit = surface.resolveCollision(point, radius, tick);
    if (hit === null || hit.depth <= 0) break;
    const { normal: [nx, ny, nz], depth } = hit;
    p[o] = x + nx * (depth + contactSlop);
    p[o + 1] = y + ny * (depth + contactSlop);
    p[o + 2] = z + nz * (depth + contactSlop);
    contact[o] = contact[o]! + nx * depth;
    contact[o + 1] = contact[o + 1]! + ny * depth;
    contact[o + 2] = contact[o + 2]! + nz * depth;
    normal[o] = nx; normal[o + 1] = ny; normal[o + 2] = nz;
    if (refresh && (nx !== 0 || ny !== 0) && p[o + 2]! <= anchor + radius + supportStepHeight) {
      const height = surface.sampleGround(p[o], p[o + 1]!, Math.max(anchor, Math.min(p[o + 2]!, anchor + supportStepHeight)), tick);
      floors[node] = height ?? -Infinity;
      if (height !== null) {
        floorAnchors[node] = height;
        const dz = height + radius + contactSlop - p[o + 2]!;
        if (dz > 0) {
          p[o + 2] = p[o + 2]! + dz;
          contact[o + 2] = contact[o + 2]! + dz;
        }
      }
    }
  }
}

function friction(p: Float64Array, previous: Float64Array, contact: Float64Array, o: number): void {
  const { frictionPushEpsilon, frictionCoefficient } = RAGDOLL_CONFIG.solver;
  const x = contact[o]!, y = contact[o + 1]!, z = contact[o + 2]!;
  const push = Math.sqrt(x * x + y * y + z * z);
  if (push < frictionPushEpsilon) return;
  const nx = x / push, ny = y / push, nz = z / push;
  const dx = p[o]! - previous[o]!, dy = p[o + 1]! - previous[o + 1]!, dz = p[o + 2]! - previous[o + 2]!;
  const normal = dx * nx + dy * ny + dz * nz;
  const tx = dx - normal * nx, ty = dy - normal * ny, tz = dz - normal * nz;
  const slip = Math.sqrt(tx * tx + ty * ty + tz * tz);
  const keep = slip === 0 ? 0 : Math.max(0, 1 - frictionCoefficient * push / slip);
  const away = Math.max(0, normal - push);
  previous[o] = p[o]! - keep * tx - away * nx;
  previous[o + 1] = p[o + 1]! - keep * ty - away * ny;
  previous[o + 2] = p[o + 2]! - keep * tz - away * nz;
}

/** Bake the impact at 120 Hz, then continue the fall at 60 Hz. */
export function simulateRagdoll(rig: RagdollRig, launch: RagdollLaunch): RagdollTrajectory {
  const { steps, dt: baseDt, gravity, solver, impact: impactCfg, ground, relax: relaxCfg, corpse, sleep } = RAGDOLL_CONFIG;
  const p = Float64Array.from(launch.positions);
  const previous = p.slice();
  const contact = new Float64Array(WIDTH);
  const normal = new Float64Array(WIDTH);
  const floors = new Float64Array(rig.nodes.length).fill(launch.groundZ);
  const feet = Math.min(p[NODE_OFFSET.ankleL + 2]!, p[NODE_OFFSET.ankleR + 2]!);
  const launchFloorProbe = Math.max(launch.groundZ, feet);
  const floorAnchors = new Float64Array(rig.nodes.length).fill(launchFloorProbe);
  const point: Point = [0, 0, 0];
  const pelvisZ = p[2]!;
  const origin: RagdollPoint = [p[0]!, p[1]!, launch.groundZ];
  const bakedSteps = steps + solver.impactSteps;
  const keyframes = new Float32Array((bakedSteps + 1) * WIDTH);
  const supportEdges = new Uint8Array(bakedSteps);
  const { forceBone, hitZone, velocity, impulse, surface, clock, nativeImpact, settledCorpses = [] } = launch;
  let tick = clock?.startTick;
  const previousFloors = surface === undefined ? null : new Float64Array(floors.length);
  const struck = forceBone === undefined ? -1 : rig.nodes.findIndex(({ bone, name }) =>
    typeof forceBone === 'number' ? bone === forceBone : name === forceBone.toLowerCase());
  const impact = struck >= 0 ? struck * 3 : hitZone === 'head' ? NODE_OFFSET.head : hitZone === 'stomach' ? NODE_OFFSET.pelvis : NODE_OFFSET.chest;
  // The live mesh can stand with part of a contact sphere below its foot
  // plane. Lift the whole launch pose so frame zero keeps the live limb shape.
  let lift = 0;
  for (let o = 0; o < WIDTH; o += 3) {
    const node = o / 3;
    if (surface !== undefined) {
      const height = surface.sampleGround(p[o]!, p[o + 1]!, Math.min(p[o + 2]!, launchFloorProbe + ground.supportStepHeight), tick);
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
  const opposed = nativeImpact && feet <= launch.groundZ + impactCfg.groundedFootTolerance
    ? Math.min(0, velocity[0] * fx + velocity[1] * fy) * impactCfg.opposedVelocityDamp
    : 0;
  for (let o = 0; o < WIDTH; o += 3) {
    const torso = o === NODE_OFFSET.chest || o === NODE_OFFSET.pelvis || o === NODE_OFFSET.neck;
    const spread = o === impact ? 1 : nativeImpact
      ? (torso ? impactCfg.nativeTorsoSpread : impactCfg.nativeLimbSpread)
      : (torso ? impactCfg.fallbackTorsoSpread : impactCfg.fallbackLimbSpread);
    // Lose the upright balance even on a stationary or vertical hit. The
    // contact response after launch decides where the limbs come to rest.
    const tip = (p[o + 2]! - pelvisZ) * impactCfg.tipFactor;
    previous[o] = p[o]! - (velocity[0] - opposed * fx + spread * impulse[0] - tip * ix) * (baseDt / 2);
    previous[o + 1] = p[o + 1]! - (velocity[1] - opposed * fy + spread * impulse[1] - tip * iy) * (baseDt / 2);
    previous[o + 2] = p[o + 2]! - (velocity[2] + spread * impulse[2]) * (baseDt / 2);
    collide(p, contact, normal, surface, floors, floorAnchors, true, false, point, o, tick);
  }

  let quiet = 0;
  let settledAt = RAGDOLL_SECONDS;
  let lastStep = bakedSteps;
  for (let step = 0; step <= bakedSteps; step++) {
    const age = bakedStep(step) * baseDt;
    if (clock !== undefined) tick = clock.startTick + age * clock.tickRate;
    if (step !== 0) {
      const impactPhase = step <= solver.impactSteps * 2;
      const dt = impactPhase ? baseDt / 2 : baseDt;
      const damping = (impactPhase ? Math.sqrt(solver.linearDamping) : solver.linearDamping)
        * (step === solver.impactSteps * 2 + 1 ? 2 : 1);
      const iterations = step <= solver.impactIterationStepThreshold ? solver.impactIterations : solver.iterations;
      const relax = Math.max(0, Math.min(1, (age - relaxCfg.startSeconds) / relaxCfg.durationSeconds));
      const pelvisNode = NODE_OFFSET.pelvis / 3;
      const groundedTorso = p[NODE_OFFSET.pelvis + 2]! <= floors[pelvisNode]! + ground.torsoClearance
        && p[NODE_OFFSET.chest + 2]! <= floors[NODE_OFFSET.chest / 3]! + ground.torsoClearance
        && p[NODE_OFFSET.head + 2]! <= floors[NODE_OFFSET.head / 3]! + ground.headClearance
        && floors.every((floor) => Math.abs(floor - floors[pelvisNode]!) < ground.levelFloorTolerance);
      contact.fill(0);
      normal.fill(0);
      for (let o = 0; o < WIDTH; o += 3) {
        const x = p[o]!, y = p[o + 1]!, z = p[o + 2]!;
        p[o] = x + (x - previous[o]!) * damping;
        p[o + 1] = y + (y - previous[o + 1]!) * damping;
        p[o + 2] = z + (z - previous[o + 2]!) * damping - gravity * dt * dt;
        previous[o] = x; previous[o + 1] = y; previous[o + 2] = z;
      }
      for (let iteration = 0; iteration < iterations; iteration++) {
        // Resolve hinge direction before length, and project contacts last.
        if (iteration < solver.hingeIterations) {
          constrainHinges(p);
          if (relax > 0) for (const limit of rig.restingLimits) constrainDistance(p, normal, limit, relax);
          for (const limit of rig.limbLimits) constrainDistance(p, normal, limit);
        }
        // Limit resting splay on level ground. On uneven support, let each
        // foot find its own contact without pulling it off a step.
        if (groundedTorso) {
          const excess = distance(p, NODE_OFFSET.ankleL, NODE_OFFSET.ankleR) - LEG_SPREAD.max;
          if (excess > 0) constrainDistance(p, normal, LEG_SPREAD, Math.min(1, LEG_SPREAD.weight / excess));
        }
        for (const link of rig.distances) constrainDistance(p, normal, link);
        if (age >= corpse.separateAfterSeconds) for (const body of settledCorpses) {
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
          if (Math.abs(before - after) <= ground.supportEdgeStepTolerance) continue;
          const previousZ = origin[2] + keyframes[(step - 1) * WIDTH + j * 3 + 2]!;
          if (Math.min(previousZ, p[j * 3 + 2]!) < Math.max(before, after) + RADII[j]! - ground.supportEdgeStepTolerance) {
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
    if (age < sleep.minAgeSeconds || contact[NODE_OFFSET.pelvis + 2]! <= 0 || contact[NODE_OFFSET.head + 2]! <= 0) { quiet = 0; continue; }
    let slide = 0;
    for (let axis = 0; axis < WIDTH; axis++) slide = Math.max(slide, Math.abs(p[axis]! - previous[axis]!));
    quiet = slide < sleep.maxSlidePerStep ? quiet + 1 : 0;
    if (quiet < sleep.requiredQuietFrames || settledCorpses.some((body) => age < body.activeAfter)) continue;
    settledAt = age;
    lastStep = step;
    break;
  }
  // Once the body is supported, release the soft posture constraints and
  // finish the hard links against its final contacts before holding the pose.
  const level = floors.every((floor) => Math.abs(floor - floors[NODE_OFFSET.pelvis / 3]!) < ground.levelFloorTolerance);
  for (let iteration = 0; iteration < solver.restIterations; iteration++) {
    if (iteration < solver.restIterations / 2) {
      for (const limit of rig.restingLimits) constrainDistance(p, normal, limit);
      if (level) constrainDistance(p, normal, LEG_SPREAD);
    }
    for (const link of rig.distances) constrainDistance(p, normal, link);
    const last = iteration === solver.restIterations - 1;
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
  const { steps, solver } = RAGDOLL_CONFIG;
  const age = Math.max(0, Math.min(steps, seconds * RAGDOLL_HZ));
  const phase = age + Math.min(age, solver.impactSteps);
  const boundary = Math.round(phase);
  const frame = Math.abs(phase - boundary) < solver.phaseSnapEpsilon ? boundary : phase;
  const start = Math.floor(frame), end = Math.min(steps + solver.impactSteps, start + 1);
  const mix = trajectory.supportEdges[start] === 1 ? 0 : frame - start;
  const { keyframes, origin } = trajectory;
  for (let axis = 0; axis < WIDTH; axis++) {
    const a = keyframes[start * WIDTH + axis]!;
    out[axis] = origin[axis % 3]! + a + (keyframes[end * WIDTH + axis]! - a) * mix;
  }
}
