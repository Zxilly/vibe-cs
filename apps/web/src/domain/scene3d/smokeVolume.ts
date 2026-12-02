import {
  BackSide, BoxGeometry, Data3DTexture, GLSL3, LinearFilter, Mesh, RedFormat, RGBAFormat, RepeatWrapping,
  ShaderMaterial, Sphere, UnsignedByteType, Vector2, Vector3, type Box3, type DepthTexture, type IUniform,
} from 'three';

import type { ReplayBulletTrace } from '../../shared/desktop/dto';
import { MAP_ACTOR_PROBES, type MapActorProbeUniforms } from './mapActorProbes';
import { TONEMAP } from './mapSceneShaders';
import { SmokeBulletChannels, SMOKE_BULLET_SHADER } from './smokeBulletChannels';
import {
  SMOKE_BRICK_MASK_WORDS, SMOKE_BRICKS_PER_AXIS, SMOKE_CELL as CELL, SMOKE_EDGE as EDGE,
  writeSmokeBrickMask, type SmokeVoxelRuns,
} from './smokeGrid';
import type { Point3 } from './sceneMath';

const HALF = EDGE * CELL / 2;
const TARGET_STEP = 6;
const MAX_STEPS = Math.ceil(Math.sqrt(3) * EDGE * CELL / TARGET_STEP) + 1;
const EMPTY_GROUP_STEPS = 4;
const NOISE_CELLS = 8;
const NOISE_EDGE = 32;
// Fit the binary occupancy transfer to the native Mirage comparison.
const CORE_DENSITY = 0.35;
const SMOKE_DYE_MIX = 0.4;

let noiseTable: Uint8Array<ArrayBuffer> | undefined;

/** A periodic table of squared distances to the nearest jittered cell site. */
function cellularNoise(): Uint8Array<ArrayBuffer> {
  const wrap = (index: number) => index & (NOISE_CELLS - 1);
  const fraction = (value: number) => value - Math.floor(value);
  const sites = Array.from({ length: NOISE_CELLS ** 3 }, (_, index): Point3 => {
    let x = fraction((index % NOISE_CELLS) * 0.1031);
    let y = fraction((Math.floor(index / NOISE_CELLS) % NOISE_CELLS) * 0.11369);
    let z = fraction(Math.floor(index / (NOISE_CELLS ** 2)) * 0.13787);
    const offset = x * (y + 19.19) + y * (x + 19.19) + z * (z + 19.19);
    x += offset;
    y += offset;
    z += offset;
    return [fraction((x + y) * z), fraction((x + z) * y), fraction((y + z) * x)];
  });
  const nearest = new Float64Array(NOISE_EDGE ** 3).fill(1);
  const samplesPerCell = NOISE_EDGE / NOISE_CELLS;
  const centres = Float64Array.from({ length: NOISE_EDGE }, (_, i) => (i + 0.5) * NOISE_CELLS / NOISE_EDGE);
  const first = (cell: number) => Math.max(0, (cell - 1) * samplesPerCell);
  const end = (cell: number) => Math.min(NOISE_EDGE, (cell + 2) * samplesPerCell);
  // A site affects the samples whose 3-by-3-by-3 neighbourhood contains it.
  for (let z = -1; z <= NOISE_CELLS; z += 1) {
    const firstZ = first(z), endZ = end(z);
    for (let y = -1; y <= NOISE_CELLS; y += 1) {
      const firstY = first(y), endY = end(y);
      for (let x = -1; x <= NOISE_CELLS; x += 1) {
        const [sx, sy, sz] = sites[wrap(x) + NOISE_CELLS * (wrap(y) + NOISE_CELLS * wrap(z))]!;
        const siteX = x + sx, siteY = y + sy, siteZ = z + sz;
        const firstX = first(x), endX = end(x);
        for (let pz = firstZ; pz < endZ; pz += 1) {
          const dz = siteZ - centres[pz]!;
          const dz2 = dz * dz;
          for (let py = firstY; py < endY; py += 1) {
            const dy = siteY - centres[py]!;
            const dy2 = dy * dy;
            const row = NOISE_EDGE * (py + NOISE_EDGE * pz);
            for (let px = firstX; px < endX; px += 1) {
              const dx = siteX - centres[px]!;
              const at = row + px;
              nearest[at] = Math.min(nearest[at]!, dx * dx + dy2 + dz2);
            }
          }
        }
      }
    }
  }
  // Each axis stores the signed difference between the two neighbouring noise texels.
  // Pack it beside density so the marcher filters both with the same two texture reads.
  const packed = new Uint8Array(nearest.length * 4);
  const mask = NOISE_EDGE - 1;
  const sample = (x: number, y: number, z: number) => nearest[(x & mask) + NOISE_EDGE * ((y & mask) + NOISE_EDGE * (z & mask))]!;
  const encode = (difference: number) => 128 + Math.round(127 * difference);
  for (let z = 0; z < NOISE_EDGE; z++) {
    for (let y = 0; y < NOISE_EDGE; y++) {
      for (let x = 0; x < NOISE_EDGE; x++) {
        const at = x + NOISE_EDGE * (y + NOISE_EDGE * z);
        packed[4 * at] = Math.round(255 * nearest[at]!);
        packed[4 * at + 1] = encode(sample(x + 1, y, z) - sample(x - 1, y, z));
        packed[4 * at + 2] = encode(sample(x, y + 1, z) - sample(x, y - 1, z));
        packed[4 * at + 3] = encode(sample(x, y, z + 1) - sample(x, y, z - 1));
      }
    }
  }
  return packed;
}

/** One texture per renderer, backed by shared immutable samples. */
export function createSmokeNoise(): Data3DTexture {
  const noise = new Data3DTexture(noiseTable ??= cellularNoise(), NOISE_EDGE, NOISE_EDGE, NOISE_EDGE);
  noise.format = RGBAFormat;
  noise.type = UnsignedByteType;
  noise.magFilter = noise.minFilter = LinearFilter;
  noise.wrapS = noise.wrapT = noise.wrapR = RepeatWrapping;
  noise.needsUpdate = true;
  return noise;
}

const DEFAULT_VOLUME_TINT: Point3 = [0.79, 0.75, 0.68];
const NO_TINT: Point3 = [1, 1, 1];

const LUMA: Point3 = [0.2125, 0.7154, 0.0721];
const luminance = ([red, green, blue]: Point3) => red * LUMA[0] + green * LUMA[1] + blue * LUMA[2];
const VOLUME_BRIGHTNESS = luminance(DEFAULT_VOLUME_TINT);

/**
 * The installed smoke shader blends luminance-matched tint into the scattered
 * light at a base weight of one half. The demo carries the RGB, and the preview
 * uses a slightly weaker tint to fit the reconstructed light.
 */
export function smokeTint(color: Point3 | undefined): Point3 {
  if (color === undefined) return NO_TINT;
  const light = luminance(color);
  if (light === 0) return NO_TINT;
  return [
    1 - SMOKE_DYE_MIX + SMOKE_DYE_MIX * color[0] / light,
    1 - SMOKE_DYE_MIX + SMOKE_DYE_MIX * color[1] / light,
    1 - SMOKE_DYE_MIX + SMOKE_DYE_MIX * color[2] / light,
  ];
}

type SceneLightUniforms = Record<'mapOutputLinear' | 'toneCurve' | 'toneRange' | 'sunDirection' | 'sunColor', IUniform>;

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
${TONEMAP}${MAP_ACTOR_PROBES}
${SMOKE_BULLET_SHADER}
uniform sampler3D voxels;
uniform highp uvec4 occupiedBricks[${SMOKE_BRICK_MASK_WORDS / 4}];
uniform sampler3D smokeNoise;
uniform sampler2D sceneDepth;
uniform bool hasSceneDepth;
uniform vec2 depthRange;
uniform float opacity;
uniform float smokeAge;
uniform vec3 smokeTint;
uniform vec3 smokeDye;
uniform vec3 sunDirection;
uniform vec3 sunColor;
uniform vec3 occupiedMin;
uniform vec3 occupiedMax;
in vec3 point;
in vec3 centre;
in vec4 clipPosition;
out vec4 outputColor;
#define gl_FragColor outputColor

ivec3 smokeBrick(vec3 uvw) {
  return clamp(ivec3(floor(uvw * ${SMOKE_BRICKS_PER_AXIS.toFixed(1)})), ivec3(0), ivec3(${SMOKE_BRICKS_PER_AXIS - 1}));
}

bool brickIsEmpty(ivec3 brick) {
  int index = brick.x + ${SMOKE_BRICKS_PER_AXIS} * (brick.y + ${SMOKE_BRICKS_PER_AXIS} * brick.z);
  return (occupiedBricks[index >> 7][(index >> 5) & 3] & (1u << uint(index & 31))) == 0u;
}

// The installed smoke shader mixes coarse and fine advected cellular noise.
vec2 turbulenceAt(vec3 world, vec3 lightDirection) {
  vec3 coarse = world * 0.023 - vec3(0.0, 0.0, smokeAge * 0.115);
  vec3 fine = world * 0.06 - vec3(0.0, 0.0, smokeAge * 0.48);
  vec4 low = texture(smokeNoise, coarse / ${NOISE_CELLS.toFixed(1)});
  vec4 high = texture(smokeNoise, fine / ${NOISE_CELLS.toFixed(1)});
  // The stored differences span two lattice samples. Convert their gradients
  // to optical-density change along the light direction in Source coordinates.
  vec3 gradient = (0.60 * 0.023 * (low.gba * 255.0 - 128.0)
                 + 0.28 * 0.060 * (high.gba * 255.0 - 128.0)) * (${(NOISE_EDGE / (2 * NOISE_CELLS)).toFixed(1)} / 127.0);
  return vec2(1.0 - dot(vec2(0.60, 0.28), vec2(low.r, high.r)), dot(gradient, lightDirection));

}

void main() {
  vec3 origin = cameraPosition - centre;
  vec3 ray = normalize(point - cameraPosition);
  vec3 inverse = sign(ray + 1e-8) / max(abs(ray), vec3(1e-8));
  vec3 a = (occupiedMin - origin) * inverse;
  vec3 b = (occupiedMax - origin) * inverse;
  vec3 front = min(a, b);
  vec3 back = max(a, b);
  float alongZ = -(viewMatrix * vec4(ray, 0.0)).z;
  float first = max(max(max(max(front.x, front.y), front.z), 0.0) + 6.0, depthRange.x / alongZ);
  float last = min(min(back.x, back.y), back.z);
  if (hasSceneDepth) {
    vec2 screen = clipPosition.xy / clipPosition.w * 0.5 + 0.5;
    float depth = texture(sceneDepth, screen).r;
    last = min(last, -perspectiveDepthToViewZ(depth, depthRange.x, depthRange.y) / alongZ - 2.0);
  }
  if (last <= first) discard;
  uint channelMask = smokeBulletCount > 0 ? smokeBulletRayMask(origin, ray) : 0u;
  float steps = ceil((last - first) / ${TARGET_STEP.toFixed(1)});
  float stepSize = (last - first) / steps;
  // Taper the optical depth so even a ray through the whole cloud clears
  // gradually in the final part of the lifetime.
  float stepOpticalScale = stepSize * opacity * opacity;
  float alpha = 0.0;
  float brightness = 0.0;
  vec3 sourceSun = vec3(sunDirection.x, -sunDirection.z, sunDirection.y) * step(1e-6, dot(sunColor, sunColor));
  float visibleDistance = 0.0;
  for (int step = 0; step < ${MAX_STEPS}; ++step) {
    if (float(step) >= steps) break;
    float distanceAlongRay = first + (float(step) + 0.5) * stepSize;
    vec3 p = origin + ray * distanceAlongRay;
    // The network grid is Source XYZ. Three uses X, Z, -Y.
    vec3 uvw = vec3(p.x, -p.z, p.y) / ${String(EDGE * CELL)}.0 + 0.5;
    if ((step & ${EMPTY_GROUP_STEPS - 1}) == 0) {
      ivec3 brick = smokeBrick(uvw);
      if (brickIsEmpty(brick)) {
        float tailStep = min(float(step + ${EMPTY_GROUP_STEPS - 1}), steps - 1.0);
        vec3 tail = origin + ray * (first + (tailStep + 0.5) * stepSize);
        vec3 tailUV = vec3(tail.x, -tail.z, tail.y) / ${String(EDGE * CELL)}.0 + 0.5;
        // Ray coordinates are monotone. The intervening samples are all empty
        // if the two endpoints land in the same brick.
        if (all(equal(brick, smokeBrick(tailUV)))) step += ${EMPTY_GROUP_STEPS - 1};
        continue;
      }
    }
    float hole = 0.;
    if (channelMask != 0u) {
      vec4 channel = smokeBulletInfluence(p, channelMask);
      uvw += vec3(channel.x, -channel.z, channel.y) / ${String(EDGE * CELL)}.0;
      hole = channel.w;
    }
    float cell = max(0., mix(texture(voxels, uvw).r, -0.05, hole));
    if (cell <= 0.0) continue;
    vec3 world = centre + p;
    vec2 sampleNoise = turbulenceAt(vec3(world.x, -world.z, world.y), sourceSun);
    float turbulence = sampleNoise.x;
    float wave = max(0.5, (abs(sin(uvw.x * 18.84 + smokeAge * 0.7))
      + abs(cos(uvw.y * 31.4 + smokeAge * 0.5))) * 0.5);
    float density = cell * ${CORE_DENSITY} * wave;
    density = clamp(density * (2.0 - clamp(distanceAlongRay * 0.1, 0.0, 1.0)), 0.0, 1.0);
    float core = smoothstep(0.0, 0.2, 2.0 * density - 1.0 + turbulence);
    // Keep low-density fringes visible where the sharper core transfer drops
    // to zero. Integrate extinction over the actual distance and fade density
    // before integration so long sight lines can dissolve smoothly.
    float fringe = smoothstep(0.0, 0.56, cell) * mix(0.45, 1.35, turbulence);
    float opticalDepth = stepOpticalScale * (0.15 * fringe + 0.22 * core);
    float contribution = (1.0 - alpha) * (1.0 - exp2(-opticalDepth));
    alpha += contribution;
    // Estimate the change towards the sun over 2.5 smoke cells. Fill light
    // limits the dark side, and the lit side stays near the map probe's radiance.
    float illumination = clamp(1.0 + sampleNoise.y * ${(2.5 * CELL).toFixed(1)}, 0.42, 1.30);
    brightness += contribution * (0.34 + 0.94 * turbulence) * illumination;
    if (hasActorProbes) visibleDistance += contribution * distanceAlongRay;
    if (alpha > 0.991) {
      alpha = 1.0;
      break;
    }
  }
  if (alpha < 0.00001) discard;
  vec3 colour = (brightness / alpha) * smokeTint;
  if (hasActorProbes) {
    // The native smoke lighting atlas varies through the cloud. One map
    // probe lookup at this ray's absorption-weighted point approximates it.
    vec3 radial = origin + ray * (visibleDistance / alpha);
    vec4 probe = sampleActorProbe(centre + radial);
    float facing = clamp(dot(radial / max(length(radial), 1e-6), sunDirection) * 0.8 + 0.2, 0.0, 1.0);
    vec3 light = (0.5 * actorProbeIrradiance(probe) + clamp(sunColor, 0.0, 1.0) * (facing * facing * probe.a))
      * (brightness / alpha);
    const vec3 luma = vec3(${LUMA.join(', ')});
    vec3 dyed = light * smokeDye;
    colour = mapTonemap(mix(light, dyed * (dot(light, luma) / dot(dyed + 0.001, luma)), ${SMOKE_DYE_MIX}));
  }
  // Soften partially covered rays once the cloud has expanded. The existing
  // growth and fade still control coverage at the ends of the lifetime.
  float mature = smoothstep(1.0, 1.5, smokeAge) * smoothstep(0.88, 0.99, opacity);
  gl_FragColor = vec4(colour, mix(alpha, alpha * alpha, mature));
  #include <colorspace_fragment>
}
`;

/** Replayed smoke density in the Source voxel grid. */
export class SmokeVolume {
  private readonly bullets = new SmokeBulletChannels();
  private readonly cells = new Uint8Array(EDGE ** 3);
  private readonly texture = new Data3DTexture(this.cells, EDGE, EDGE, EDGE);
  private readonly uniform = {
    voxels: { value: this.texture },
    occupiedBricks: { value: new Uint32Array(SMOKE_BRICK_MASK_WORDS) },
    sceneDepth: { value: null as DepthTexture | null },
    hasSceneDepth: { value: false },
    depthRange: { value: new Vector2(2, 50_000) },
    opacity: { value: 1 },
    smokeAge: { value: 0 },
    smokeTint: { value: new Vector3(...DEFAULT_VOLUME_TINT) },
    smokeDye: { value: new Vector3(...DEFAULT_VOLUME_TINT) },
    occupiedMin: { value: new Vector3() },
    occupiedMax: { value: new Vector3() },
  };
  private readonly geometry = new BoxGeometry(1, 1, 1);
  private readonly material: ShaderMaterial;
  readonly mesh: Mesh<BoxGeometry, ShaderMaterial>;
  private previous: SmokeVoxelRuns | null = null;
  private previousColor: Point3 | undefined;

  constructor(
    { mapOutputLinear, toneCurve, toneRange, sunDirection, sunColor }: SceneLightUniforms,
    { actorProbes, probeOrigin, probeInvSize, probeHalfTexel, hasActorProbes }: MapActorProbeUniforms,
    noise: Data3DTexture,
  ) {
    this.material = new ShaderMaterial({ vertexShader, fragmentShader,
      uniforms: { mapOutputLinear, toneCurve, toneRange, sunDirection, sunColor, actorProbes, probeOrigin, probeInvSize,
        probeHalfTexel, hasActorProbes, smokeNoise: { value: noise }, ...this.uniform, ...this.bullets.uniforms },
      glslVersion: GLSL3, side: BackSide, transparent: true, depthWrite: false, depthTest: false });
    this.mesh = new Mesh(this.geometry, this.material);
    this.texture.format = RedFormat;
    this.texture.type = UnsignedByteType;
    this.texture.magFilter = LinearFilter;
    this.texture.minFilter = LinearFilter;
    this.geometry.boundingSphere = new Sphere();
    this.mesh.renderOrder = 31;
  }

  get voxelRuns(): SmokeVoxelRuns | null { return this.previous; }
  get densityTexture(): Data3DTexture { return this.texture; }
  setBulletTraces(traces: readonly ReplayBulletTrace[], tick: number, tickRate: number, born: number): void {
    this.bullets.set(traces, tick, tickRate, born, this.mesh.position, this.uniform.occupiedMin.value, this.uniform.occupiedMax.value);
  }
  get voxelCells(): Readonly<Uint8Array> { return this.cells; }
  get opacity(): number { return this.uniform.opacity.value; }

  set(runs: SmokeVoxelRuns, opacity: number, age: number, color?: Point3): void {
    this.uniform.opacity.value = opacity;
    this.uniform.smokeAge.value = age;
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
    writeSmokeBrickMask(this.uniform.occupiedBricks.value, runs);
    this.cells.fill(0);
    let minX = EDGE, minY = EDGE, minZ = EDGE;
    let maxX = 0, maxY = 0, maxZ = 0;
    for (const [start, length, density] of runs) {
      const end = start + length - 1;
      this.cells.fill(density, start, end + 1);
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

  /** World bounds of the proxy drawn by the volume vertex shader. */
  depthBounds(target: Box3): Box3 {
    target.set(this.uniform.occupiedMin.value, this.uniform.occupiedMax.value).applyMatrix4(this.mesh.matrixWorld);
    // Match the slack used for static map bounds around float32 vertex transforms.
    return target.expandByScalar(0.01 + Math.max(target.min.length(), target.max.length()) * 1e-6);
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
