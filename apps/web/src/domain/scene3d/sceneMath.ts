import type { CameraPoseDiagnostic, CameraSample } from '../../shared/desktop/dto';

export type Point3 = readonly [number, number, number];

const SCENE_MATH_CONFIG = {
  degToRad: Math.PI / 180,
  radToDeg: 180 / Math.PI,
  /** HLAE/Source horizontal FOV is referenced to a 4:3 aperture. */
  sourceFovAspectRatio: 3 / 4,
  /** Clearance above head height before snapping to a quantisation midpoint. */
  cutawayHeadClearance: 8,
  cutawayGridHalfStep: 0.5,
  vertexComponents: 3,
  segmentComponents: 6,
} as const;

/** Fit the recording aperture without cropping or stretching its projection. */
export function cameraViewport(width: number, height: number, aspectRatio: number | null) {
  const fittedWidth = aspectRatio === null ? width : Math.min(width, height * aspectRatio);
  const fittedHeight = aspectRatio === null ? height : Math.min(height, width / aspectRatio);
  return { x: (width - fittedWidth) / 2, y: (height - fittedHeight) / 2, width: fittedWidth, height: fittedHeight };
}

export function cameraPoseHasIssue(pose: CameraPoseDiagnostic | undefined): boolean {
  return pose !== undefined && (pose.insideSolid || pose.nearWall || pose.crossedSurface || pose.headOccluded === true
    || pose.chestOccluded === true || pose.targetInView === false);
}

/** Connect only the supplied Rust samples; diagnostics color those exact segments. */
export function cameraPathSegments(samples: readonly CameraSample[], diagnostics: readonly CameraPoseDiagnostic[]) {
  const { segmentComponents, vertexComponents } = SCENE_MATH_CONFIG;
  const count = Math.max(0, samples.length - 1);
  const positions = new Float32Array(count * segmentComponents);
  const problems: boolean[] = [];
  for (let index = 0; index < count; index += 1) {
    for (let end = 0; end < 2; end += 1) {
      const point = samples[index + end]!.position;
      positions.set(sourcePoint([point.x, point.y, point.z]), index * segmentComponents + end * vertexComponents);
    }
    problems.push(cameraPoseHasIssue(diagnostics[index]) || cameraPoseHasIssue(diagnostics[index + 1]));
  }
  return { positions, problems };
}

/** A proper rotation: Source +X forward/+Y left/+Z up -> Three Y-up. */
export function sourcePoint(point: Point3): [number, number, number] {
  return [point[0], point[2], -point[1]];
}

export function playerDirection(yaw: number, pitch: number): [number, number, number] {
  const horizontal = yaw * SCENE_MATH_CONFIG.degToRad;
  const vertical = pitch * SCENE_MATH_CONFIG.degToRad;
  return sourcePoint([Math.cos(vertical) * Math.cos(horizontal), Math.cos(vertical) * Math.sin(horizontal), -Math.sin(vertical)]);
}

/** HLAE/Source FOV is horizontal at 4:3; Three expects a vertical angle. */
export function verticalFov(sourceFov: number): number {
  const halfAngle = sourceFov * 0.5 * SCENE_MATH_CONFIG.degToRad;
  return 2 * Math.atan(Math.tan(halfAngle) * SCENE_MATH_CONFIG.sourceFovAspectRatio) * SCENE_MATH_CONFIG.radToDeg;
}

/**
 * Horizontal map surfaces lie exactly on the scene's quantisation levels. Cut
 * halfway between two levels so that none of them is bisected into noise.
 */
export function cutawayHeight(footHeight: number, headHeight: number, gridOrigin: number, gridStep: number): number {
  const level = Math.floor((footHeight + headHeight + SCENE_MATH_CONFIG.cutawayHeadClearance - gridOrigin) / gridStep);
  return gridOrigin + (level - SCENE_MATH_CONFIG.cutawayGridHalfStep) * gridStep;
}

/** Converts a supplied Rust pose. No campath interpolation occurs in the browser. */
export function cameraView(sample: CameraSample) {
  const [x, y, z, w] = sample.quaternion;
  const forward = sourcePoint([1 - 2 * (y * y + z * z), 2 * (x * y + z * w), 2 * (x * z - y * w)]);
  const up = sourcePoint([2 * (x * z + y * w), 2 * (y * z - x * w), 1 - 2 * (x * x + y * y)]);
  const position = sourcePoint([sample.position.x, sample.position.y, sample.position.z]);
  return { position, forward, up, fov: verticalFov(sample.fov) };
}

/** The nearest authoritative sampled pose, clamped at the shot endpoints. */
export function cameraSampleAtTick(samples: readonly CameraSample[], tick: number): CameraSample | null {
  if (samples.length === 0) return null;
  let low = 0;
  let high = samples.length;
  while (low < high) {
    const middle = (low + high) >>> 1;
    if (samples[middle]!.tick < tick) low = middle + 1;
    else high = middle;
  }
  const right = samples[Math.min(low, samples.length - 1)]!;
  const left = samples[Math.max(0, low - 1)]!;
  return tick - left.tick <= right.tick - tick ? left : right;
}
