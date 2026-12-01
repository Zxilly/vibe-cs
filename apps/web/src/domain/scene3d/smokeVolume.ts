import {
  BackSide, BoxGeometry, Data3DTexture, GLSL3, LinearFilter, Mesh, RedFormat,
  ShaderMaterial, Sphere, UnsignedByteType, Vector2, Vector3, Vector4, type DepthTexture, type IUniform,
} from 'three';

import type { MapActorLighting } from '../../data/mapSceneBinary';
import { TONEMAP } from './mapSceneShaders';
import type { Point3 } from './sceneMath';

const EDGE = 32;
const CELL = 12;
const HALF = EDGE * CELL / 2;

const DEFAULT_VOLUME_TINT: Point3 = [0.79, 0.75, 0.68];
const NO_TINT: Point3 = [1, 1, 1];

const LUMA: Point3 = [0.2125, 0.7154, 0.0721];
const luminance = ([red, green, blue]: Point3) => red * LUMA[0] + green * LUMA[1] + blue * LUMA[2];
const VOLUME_BRIGHTNESS = luminance(DEFAULT_VOLUME_TINT);

/**
 * The installed smoke shader blends luminance-matched tint into the scattered
 * light at a base weight of one half. The demo carries the RGB, and the preview
 * applies its chroma to the preview's light and opacity model.
 */
export function smokeTint(color: Point3 | undefined): Point3 {
  if (color === undefined) return NO_TINT;
  const light = luminance(color);
  if (light === 0) return NO_TINT;
  return [
    0.5 + color[0] / (2 * light),
    0.5 + color[1] / (2 * light),
    0.5 + color[2] / (2 * light),
  ];
}

type SceneLightUniforms = Record<'toneCurve' | 'toneRange' | 'sunDirection' | 'sunColor', IUniform>;

/** Interpolate the map's encoded probe texels, as the actor shader's sampler does. */
function probeAt(grid: MapActorLighting, position: Point3, light: Vector4): void {
  const [width, height, depth] = grid.dimensions;
  const coordinate = [width, height, depth].map((size, axis) =>
    Math.max(0, Math.min(size - 1, (position[axis]! - grid.origin[axis]!) / grid.step)));
  const lower = coordinate.map(Math.floor);
  const upper = lower.map((edge, axis) => Math.min(edge + 1, grid.dimensions[axis]! - 1));
  const fraction = coordinate.map((value, axis) => value - lower[axis]!);
  const offset = (x: number, y: number, z: number) => 4 * (x + width * (y + height * z));
  const sample = [0, 0, 0, 0];
  for (let z = 0; z < 2; z += 1) {
    for (let y = 0; y < 2; y += 1) {
      for (let x = 0; x < 2; x += 1) {
        const at = offset((x === 0 ? lower : upper)[0]!, (y === 0 ? lower : upper)[1]!, (z === 0 ? lower : upper)[2]!);
        const weight = (x === 0 ? 1 - fraction[0]! : fraction[0]!)
          * (y === 0 ? 1 - fraction[1]! : fraction[1]!) * (z === 0 ? 1 - fraction[2]! : fraction[2]!);
        for (let channel = 0; channel < 4; channel += 1) sample[channel] = sample[channel]! + weight * grid.data[at + channel]!;
      }
    }
  }
  const irradiance = (value: number) => (value / 255) ** 2 * 4;
  light.set(irradiance(sample[0]!), irradiance(sample[1]!), irradiance(sample[2]!), sample[3]! / 255);
}

const vertexShader = `
uniform vec3 occupiedMin;
uniform vec3 occupiedMax;
out vec3 point;
out vec3 centre;
out vec4 clipPosition;
void main() {
  centre = modelMatrix[3].xyz;
  point = (modelMatrix * vec4(mix(occupiedMin, occupiedMax, position + 0.5), 1.0)).xyz;
  gl_Position = projectionMatrix * viewMatrix * vec4(point, 1.0);
  clipPosition = gl_Position;
}
`;

const fragmentShader = `
precision highp sampler3D;
#include <packing>
${TONEMAP}
uniform sampler3D voxels;
uniform sampler2D sceneDepth;
uniform bool hasSceneDepth;
uniform vec2 depthRange;
uniform float opacity;
uniform vec3 smokeTint;
uniform vec3 smokeDye;
uniform vec4 smokeProbe;
uniform vec3 sunDirection;
uniform vec3 sunColor;
uniform vec3 occupiedMin;
uniform vec3 occupiedMax;
in vec3 point;
in vec3 centre;
in vec4 clipPosition;
out vec4 outputColor;
#define gl_FragColor outputColor

void main() {
  vec3 origin = cameraPosition - centre;
  vec3 ray = normalize(point - cameraPosition);
  vec3 inverse = sign(ray + 1e-8) / max(abs(ray), vec3(1e-8));
  vec3 a = (-${HALF.toFixed(1)} - origin) * inverse;
  vec3 b = ( ${HALF.toFixed(1)} - origin) * inverse;
  vec3 front = min(a, b);
  vec3 back = max(a, b);
  float alongZ = -(viewMatrix * vec4(ray, 0.0)).z;
  float first = max(max(max(front.x, front.y), front.z), depthRange.x / alongZ);
  float last = min(min(back.x, back.y), back.z);
  if (hasSceneDepth) {
    vec2 screen = clipPosition.xy / clipPosition.w * 0.5 + 0.5;
    float depth = texture(sceneDepth, screen).r;
    last = min(last, -perspectiveDepthToViewZ(depth, depthRange.x, depthRange.y) / alongZ);
  }
  if (last <= first) discard;
  float stepSize = ${String(CELL / 2)}.0;
  vec3 occupiedA = (occupiedMin - origin) * inverse;
  vec3 occupiedB = (occupiedMax - origin) * inverse;
  vec3 occupiedFront = min(occupiedA, occupiedB);
  vec3 occupiedBack = max(occupiedA, occupiedB);
  float occupiedFirst = max(max(occupiedFront.x, occupiedFront.y), occupiedFront.z);
  float occupiedLast = min(min(occupiedBack.x, occupiedBack.y), occupiedBack.z);
  float stop = min(last, occupiedLast);
  // Skip empty texels without shifting the original sample lattice or scene-depth fade.
  float skip = max(0.0, ceil((occupiedFirst - first) / stepSize - 0.5));
  float alpha = 0.0;
  float brightness = 0.0;
  float visibleDistance = 0.0;
  bool hasProbe = smokeProbe.a >= 0.0;
  for (int step = 0; step < 112; ++step) {
    float distanceAlongRay = first + (float(step) + skip + 0.5) * stepSize;
    if (distanceAlongRay >= stop || alpha > 0.985) break;
    vec3 p = origin + ray * distanceAlongRay;
    // The network grid is Source XYZ. Three uses X, Z, -Y.
    vec3 uvw = vec3(p.x, -p.z, p.y) / ${String(EDGE * CELL)}.0 + 0.5;
    float cell = texture(voxels, uvw).r;
    float rim = smoothstep(0.0, 16.0, last - distanceAlongRay);
    float contribution = (1.0 - alpha) * cell * rim * 0.29 * opacity;
    alpha += contribution;
    brightness += contribution * (0.31 + uvw.z * 0.29);
    if (hasProbe) visibleDistance += contribution * distanceAlongRay;
  }
  if (alpha < 0.004) discard;
  vec3 colour = (brightness / alpha) * smokeTint;
  if (hasProbe) {
    // Approximate the native per-sample highlight at the absorption-weighted
    // position. Ambient and sun visibility come from the map probe at the cloud.
    vec3 radial = origin + ray * (visibleDistance / alpha);
    float facing = clamp(dot(radial / max(length(radial), 1e-6), sunDirection) * 0.8 + 0.2, 0.0, 1.0);
    vec3 light = (0.5 * smokeProbe.rgb + clamp(sunColor, 0.0, 1.0) * (facing * facing * smokeProbe.a))
      * (brightness / alpha);
    const vec3 luma = vec3(${LUMA.join(', ')});
    vec3 dyed = light * smokeDye;
    colour = mapTonemap(mix(light, dyed * (dot(light, luma) / dot(dyed + 0.001, luma)), 0.5));
  }
  gl_FragColor = vec4(colour, alpha);
  #include <colorspace_fragment>
}
`;

/** A replayed network volume, with one texel per occupied Source cell. */
export class SmokeVolume {
  private readonly cells = new Uint8Array(EDGE ** 3);
  private readonly texture = new Data3DTexture(this.cells, EDGE, EDGE, EDGE);
  private readonly uniform = {
    voxels: { value: this.texture },
    sceneDepth: { value: null as DepthTexture | null },
    hasSceneDepth: { value: false },
    depthRange: { value: new Vector2(2, 50_000) },
    opacity: { value: 1 },
    smokeTint: { value: new Vector3(...DEFAULT_VOLUME_TINT) },
    smokeDye: { value: new Vector3(...DEFAULT_VOLUME_TINT) },
    smokeProbe: { value: new Vector4(0, 0, 0, -1) },
    occupiedMin: { value: new Vector3() },
    occupiedMax: { value: new Vector3() },
  };
  private readonly geometry = new BoxGeometry(1, 1, 1);
  private readonly material: ShaderMaterial;
  readonly mesh: Mesh<BoxGeometry, ShaderMaterial>;
  private previous: readonly (readonly [number, number])[] | null = null;
  private previousColor: Point3 | undefined;
  private probeGrid: MapActorLighting | null = null;
  private readonly probePosition = new Vector3();

  constructor({ toneCurve, toneRange, sunDirection, sunColor }: SceneLightUniforms) {
    this.material = new ShaderMaterial({ vertexShader, fragmentShader,
      uniforms: { toneCurve, toneRange, sunDirection, sunColor, ...this.uniform },
      glslVersion: GLSL3, side: BackSide, transparent: true, depthWrite: false, depthTest: false });
    this.mesh = new Mesh(this.geometry, this.material);
    this.texture.format = RedFormat;
    this.texture.type = UnsignedByteType;
    this.texture.magFilter = LinearFilter;
    this.texture.minFilter = LinearFilter;
    this.geometry.boundingSphere = new Sphere();
    this.mesh.renderOrder = 31;
  }

  setMapLight(grid: MapActorLighting | null, position: Point3): void {
    const { x, y, z } = this.probePosition;
    if (grid === this.probeGrid && (grid === null || (x === position[0] && y === position[1] && z === position[2]))) return;
    this.probeGrid = grid;
    this.probePosition.fromArray(position);
    if (grid === null) this.uniform.smokeProbe.value.set(0, 0, 0, -1);
    else probeAt(grid, position, this.uniform.smokeProbe.value);
  }

  set(runs: readonly (readonly [number, number])[], opacity: number, color?: Point3): void {
    this.uniform.opacity.value = opacity;
    if (color !== this.previousColor) {
      this.previousColor = color;
      this.uniform.smokeTint.value.fromArray(color === undefined ? DEFAULT_VOLUME_TINT : smokeTint(color));
      if (color !== undefined) this.uniform.smokeTint.value.multiplyScalar(VOLUME_BRIGHTNESS);
      const dye = this.uniform.smokeDye.value;
      if (color === undefined) dye.fromArray(DEFAULT_VOLUME_TINT);
      else if (luminance(color) === 0) dye.fromArray(NO_TINT);
      else dye.fromArray(color).multiplyScalar(1 / 255);
    }
    this.mesh.visible = runs.length > 0 && opacity > 0;
    if (runs === this.previous) return;
    this.previous = runs;
    if (runs.length === 0) return;
    this.cells.fill(0);
    let minX = EDGE, minY = EDGE, minZ = EDGE;
    let maxX = 0, maxY = 0, maxZ = 0;
    for (const [start, length] of runs) {
      const end = start + length - 1;
      this.cells.fill(255, start, end + 1);
      const firstRow = Math.floor(start / EDGE), lastRow = Math.floor(end / EDGE);
      const firstZ = Math.floor(firstRow / EDGE), lastZ = Math.floor(lastRow / EDGE);
      minX = Math.min(minX, firstRow === lastRow ? start % EDGE : 0);
      maxX = Math.max(maxX, firstRow === lastRow ? end % EDGE : EDGE - 1);
      minY = Math.min(minY, firstZ === lastZ ? firstRow % EDGE : 0);
      maxY = Math.max(maxY, firstZ === lastZ ? lastRow % EDGE : EDGE - 1);
      minZ = Math.min(minZ, firstZ);
      maxZ = Math.max(maxZ, lastZ);
    }
    // Linear filtering extends a cell's support half a cell past each face.
    const lower = (cell: number) => Math.max(-HALF, (cell - 0.5) * CELL - HALF);
    const upper = (cell: number) => Math.min(HALF, (cell + 1.5) * CELL - HALF);
    const low = this.uniform.occupiedMin.value.set(lower(minX), lower(minZ), -upper(maxY));
    const high = this.uniform.occupiedMax.value.set(upper(maxX), upper(maxZ), -lower(minY));
    const bounds = this.geometry.boundingSphere!;
    bounds.center.copy(low).lerp(high, 0.5);
    bounds.radius = high.distanceTo(low) * 0.5;
    this.texture.needsUpdate = true;
  }

  setSceneDepth(texture: DepthTexture | null, near: number, far: number): void {
    this.uniform.sceneDepth.value = texture;
    this.uniform.hasSceneDepth.value = texture !== null;
    this.uniform.depthRange.value.set(near, far);
  }

  dispose(): void {
    this.mesh.removeFromParent();
    this.geometry.dispose();
    this.material.dispose();
    this.texture.dispose();
  }
}
