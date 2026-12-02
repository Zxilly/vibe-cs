import {
  BackSide, BoxGeometry, Data3DTexture, HalfFloatType, GLSL3, LinearFilter, Mesh, RGBAFormat,
  ShaderMaterial, Sphere, UnsignedByteType, Vector2, Vector3, Vector4, type Box3, type DepthTexture, type IUniform,
} from 'three';

import type { ReplayBulletTrace } from '../../shared/desktop/dto';
import { MAP_ACTOR_PROBES, type MapActorProbeUniforms } from './mapActorProbes';
import type { MapLightProbe } from '../../data/mapSceneBinary';
import { smokeLightField } from './smokeLightProbe';
import type { SmokeNoiseTextures } from './smokeNoiseTexture';
import { SOURCE_SMOKE_NOISE } from './smokeNoiseShader';
import { TONEMAP } from './mapSceneShaders';
import { SmokeBulletChannels, SMOKE_BULLET_SHADER } from './smokeBulletChannels';
import {
  SMOKE_BRICK_MASK_WORDS, SMOKE_BRICKS_PER_AXIS, SMOKE_CELL as CELL, SMOKE_EDGE as EDGE,
  writeSmokeBrickMask, type SmokeVoxelRuns,
} from './smokeGrid';
import type { SmokeFieldSample } from './smokeField';
import type { Point3 } from './sceneMath';
import type { SmokeBlastLight } from './smokeBlast';

const HALF = EDGE * CELL / 2;
const TARGET_STEP = 6;
const MAX_STEPS = Math.ceil(Math.sqrt(3) * EDGE * CELL / TARGET_STEP) + 2;
const EMPTY_GROUP_STEPS = 4;
const SMOKE_DYE_MIX = 0.4;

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
uniform sampler3D smokeLightGrid;
uniform bool hasSmokeLightGrid;
uniform float fieldMix;
uniform highp uvec4 occupiedBricks[${SMOKE_BRICK_MASK_WORDS / 4}];
uniform sampler3D smokeNoise;
uniform sampler2D smokeDither;
uniform vec4 smokeViewport;
uniform sampler2D sceneDepth;
uniform bool hasSceneDepth;
uniform vec2 depthRange;
uniform float opacity;
uniform float smokeAge;
uniform float smokeClock;
uniform vec3 smokeTint;
uniform vec3 smokeDye;
uniform vec3 sunDirection;
uniform vec3 sunColor;
uniform vec4 blastLight;
uniform vec4 blastOptics;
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

${SOURCE_SMOKE_NOISE}

float smokeHistoryDensity(vec3 uvw, float edgeWeight) {
  vec4 history = texture(voxels, uvw);
  float core = mix(history.b, history.a, fieldMix);
  float expanded = mix(history.r, history.g, fieldMix);
  return mix(core, max(expanded, core), edgeWeight);
}

float entryDither() {
  ivec2 mask = textureSize(smokeDither, 0) - 1;
  if (mask.x == 0) return 0.5;
  // SV_Position uses a top-left origin within the rendered view.
  ivec2 pixel = ivec2(gl_FragCoord.x - smokeViewport.x, smokeViewport.y + smokeViewport.w - gl_FragCoord.y);
  float blueNoise = texelFetch(smokeDither, pixel & mask, 0).r;
  return fract(blueNoise + smokeClock * 0.618034);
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
  float entry = max(max(front.x, front.y), front.z);
  float jitter = entryDither() * 0.8 * ${TARGET_STEP.toFixed(1)} * (0.1 + 0.7 * clamp((entry + 150.) * 0.05, 0., 1.));
  float first = max(max(entry, 4.) + jitter, depthRange.x / alongZ);
  float last = min(min(back.x, back.y), back.z);
  if (hasSceneDepth) {
    vec2 screen = clipPosition.xy / clipPosition.w * 0.5 + 0.5;
    float depth = texture(sceneDepth, screen).r;
    float sceneDistance = -perspectiveDepthToViewZ(depth, depthRange.x, depthRange.y) / alongZ;
    last = min(last, sceneDistance - 2.0);
  }
  if (last <= first) discard;
  uint channelMask = smokeBulletCount > 0 ? smokeBulletRayMask(origin, ray) : 0u;
  // The native six-unit step shades the clipped endpoint. The fully opened
  // exterior aperture can use a wider step while its lower density persists.
  float stepSize = ${TARGET_STEP.toFixed(1)};
  if (blastLight.w > 0.) {
    float opening = smoothstep(0.85, 0.94, blastOptics.x) * smoothstep(0.30, 0.37, blastOptics.y);
    stepSize += 2. * opening;
  }
  float fullSteps = ceil((last - first) / stepSize);
  float steps = fullSteps + 1.;
  float opacityScale = opacity * opacity;
  float alpha = 0.0;
  float brightness = 0.0;
  vec3 radiance = vec3(0.);
  const vec3 luma = vec3(${LUMA.join(', ')});
  float dyeMix = 0.5 * (1. - smoothstep(4., 18., smokeAge));
  vec3 sourceSun = vec3(sunDirection.x, -sunDirection.z, sunDirection.y) * step(1e-6, dot(sunColor, sunColor));
  float visibleDistance = 0.0;
  float directWeight = 0.0;
  float directDyedWeight = 0.0;
  for (int step = 0; step < ${MAX_STEPS}; ++step) {
    if (float(step) >= steps) break;
    float distanceAlongRay = min(last, first + float(step) * stepSize);
    float sampleLength = float(step) < fullSteps ? stepSize : last - (first + (fullSteps - 1.) * stepSize);
    vec3 p = origin + ray * distanceAlongRay;
    // The network grid is Source XYZ. Three uses X, Z, -Y.
    vec3 uvw = vec3(p.x, -p.z, p.y) / ${String(EDGE * CELL)}.0 + 0.5;
    if ((step & ${EMPTY_GROUP_STEPS - 1}) == 0) {
      ivec3 brick = smokeBrick(uvw);
      if (brickIsEmpty(brick)) {
        float tailStep = min(float(step + ${EMPTY_GROUP_STEPS - 1}), steps - 1.0);
        vec3 tail = origin + ray * min(last, first + tailStep * stepSize);
        vec3 tailUV = vec3(tail.x, -tail.z, tail.y) / ${String(EDGE * CELL)}.0 + 0.5;
        // Ray coordinates are monotone. The intervening samples are all empty
        // if the two endpoints land in the same brick.
        if (all(equal(brick, smokeBrick(tailUV)))) step += ${EMPTY_GROUP_STEPS - 1};
        continue;
      }
    }
    float hole = 0.;
    vec3 channelOffset = vec3(0.);
    if (channelMask != 0u) {
      vec4 channel = smokeBulletInfluence(p, channelMask);
      channelOffset = channel.xyz;
      uvw += vec3(channel.x, -channel.z, channel.y) / ${String(EDGE * CELL)}.0;
      hole = channel.w;
    }
    float edgeWeight = smoothstep(10., 40., length(ray * (last - distanceAlongRay) - channelOffset));
    float cell = clamp(mix(smokeHistoryDensity(uvw, edgeWeight), -0.05, hole), 0., 1.);
    if (cell <= 0.01) continue;
    vec3 cameraUp = smokeSourceAxes(vec3(viewMatrix[0].y, viewMatrix[1].y, viewMatrix[2].y));
    vec3 cameraRight = smokeSourceAxes(vec3(viewMatrix[0].x, viewMatrix[1].x, viewMatrix[2].x));
    float upDensity = smokeHistoryDensity(uvw - 0.03 * cameraUp, edgeWeight);
    float rightDensity = smokeHistoryDensity(uvw + 0.03 * cameraRight, edgeWeight);
    vec3 normal = normalize(vec3(cell - rightDensity, upDensity - cell, 0.06));
    vec3 lightUv, lightNormal;
    vec2 sampleNoise = turbulenceAt(uvw, distanceAlongRay, alongZ, normal, sourceSun, lightUv, lightNormal);
    float turbulence = sampleNoise.x;
    float density = (cell - 0.01) / 0.99;
    density = clamp(density * (2.0 - clamp(distanceAlongRay * 0.1, 0.0, 1.0)), 0.0, 1.0);
    float core = smoothstep(0.0, 0.2, 2.0 * density - 1.0 + turbulence);
    // Keep low-density fringes visible where the sharper core transfer drops
    // to zero. Integrate extinction over the actual distance and fade density
    // before integration so long sight lines can dissolve smoothly.
    float fringe = smoothstep(0.0, 0.56, cell) * mix(0.45, 1.35, turbulence);
    float opticalDepth = sampleLength * opacityScale * (0.15 * fringe + 0.22 * core);
    float contribution = (1.0 - alpha) * (1.0 - exp2(-opticalDepth));
    alpha += contribution;
    if (hasSmokeLightGrid) {
      vec4 lpv = texture(smokeLightGrid, lightUv);
      vec3 radial = normalize(uvw - 0.5);
      float incidence = dot(mix(radial, lightNormal, 0.5), sourceSun);
      float broad = pow(clamp(0.8 * incidence + 0.2, 0., 1.), 1.5);
      float narrow = clamp(1.4 * incidence - 0.5, 0., 1.);
      float facing = lpv.a * (broad + narrow * narrow * narrow);
      // The smoke material boosts HSV saturation by 10% at fixed value.
      float value = max(max(lpv.r, lpv.g), lpv.b);
      vec3 saturated = max(vec3(0.), value + 1.1 * (lpv.rgb - value));
      vec3 ambient = min(length(saturated), 4.) * normalize(saturated + 0.001);
      float stepDensity = max(2. * density + turbulence - 1., 0.);
      ambient *= (1. - min(stepDensity, 0.25)) * clamp(1. - 0.5 * (2.4 * density - stepDensity), 0., 1.);
      ambient *= turbulence * (0.75 + 0.25 * facing) * (1. + 0.5 * lightNormal.z);
      float sunScatter = 0.175 * facing * (1. - hole);
      vec3 light = 0.6 * ambient + sunScatter * sunColor;
      vec3 dyed = light * smokeDye;
      float lightLuma = dot(light, luma);
      float dyedLuma = dot(dyed + 0.001, luma);
      radiance += contribution * mix(light, dyed * lightLuma / dyedLuma, dyeMix);
      if (blastLight.w > 0.) {
        visibleDistance += contribution * distanceAlongRay;
        if (blastOptics.x > 0.) {
          float direct = contribution * sunScatter;
          directWeight += direct;
          directDyedWeight += direct * lightLuma / dyedLuma;
        }
      }
    }
    if (!hasSmokeLightGrid) {
      float illumination = clamp(1.0 + sampleNoise.y, 0.42, 1.30);
      brightness += contribution * (0.34 + 0.94 * turbulence) * illumination;
      if (hasActorProbes) visibleDistance += contribution * distanceAlongRay;
    }
    if (alpha > 0.991) {
      alpha = 1.0;
      break;
    }
  }
  if (alpha < 0.00001) discard;
  vec3 colour = (brightness / alpha) * smokeTint;
  if (hasSmokeLightGrid) {
    if (blastLight.w > 0.) {
      // Sample the broad blast envelope at the ray's absorption-weighted point.
      // The accumulated sun term uses the same per-sample dye transfer as the total.
      vec3 d = origin + ray * (visibleDistance / alpha) - blastLight.xyz;
      float radial = 1. - smoothstep(185. * 185., 260. * 260., dot(d.xz, d.xz));
      float local = radial * (1. - smoothstep(blastOptics.z, blastOptics.w, d.y));
      vec3 direct = sunColor * mix(vec3(directWeight), smokeDye * directDyedWeight, dyeMix);
      float directCut = blastOptics.x * smoothstep(-82., -18., d.y);
      radiance -= local * (blastOptics.y * (radiance - direct) + directCut * direct);
    }
    colour = mapTonemap(radiance / alpha);
  } else if (hasActorProbes) {
    // The native smoke lighting atlas varies through the cloud. One map
    // probe lookup at this ray's absorption-weighted point approximates it.
    vec3 radial = origin + ray * (visibleDistance / alpha);
    vec4 probe = sampleActorProbe(centre + radial);
    float sunDot = dot(radial / max(length(radial), 1e-6), sunDirection);
    float broad = clamp(0.8 * sunDot + 0.2, 0., 1.);
    float narrow = clamp(1.4 * sunDot - 0.5, 0., 1.);
    // The smoke material weights direct radiance by 0.5 * 0.35. Local scattering
    // modulates the probe term independently of the map's linear HDR sun.
    vec3 direct = 0.175 * sunColor * (pow(broad, 1.5) + narrow * narrow * narrow);
    vec3 light = 0.5 * actorProbeIrradiance(probe) * (brightness / alpha) + direct;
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
  private lightGrid: Data3DTexture | null = null;
  private lightProbes: readonly MapLightProbe[] | null = null;
  private readonly lightCenter = new Vector3(NaN, NaN, NaN);
  private readonly bullets = new SmokeBulletChannels();
  private readonly cells = new Uint8Array(EDGE ** 3);
  private readonly history = new Uint8Array(4 * EDGE ** 3);
  private readonly texture = new Data3DTexture(this.history, EDGE, EDGE, EDGE);
  private readonly uniform = {
    voxels: { value: this.texture },
    smokeLightGrid: { value: null as Data3DTexture | null },
    hasSmokeLightGrid: { value: false },
    fieldMix: { value: 0 },
    occupiedBricks: { value: new Uint32Array(SMOKE_BRICK_MASK_WORDS) },
    sceneDepth: { value: null as DepthTexture | null },
    hasSceneDepth: { value: false },
    depthRange: { value: new Vector2(2, 50_000) },
    opacity: { value: 1 },
    smokeAge: { value: 0 },
    smokeClock: { value: 0 },
    smokeViewport: { value: new Vector4() },
    smokeTint: { value: new Vector3(...DEFAULT_VOLUME_TINT) },
    blastLight: { value: new Vector4() },
    blastOptics: { value: new Vector4() },
    smokeDye: { value: new Vector3(...DEFAULT_VOLUME_TINT) },
    occupiedMin: { value: new Vector3() },
    occupiedMax: { value: new Vector3() },
  };
  private readonly geometry = new BoxGeometry(1, 1, 1);
  private readonly material: ShaderMaterial;
  readonly mesh: Mesh<BoxGeometry, ShaderMaterial>;
  private previous: SmokeVoxelRuns | null = null;
  private sample: SmokeFieldSample | null = null;
  private previousColor: Point3 | undefined;

  constructor(
    { mapOutputLinear, toneCurve, toneRange, sunDirection, sunColor }: SceneLightUniforms,
    { actorProbes, probeOrigin, probeInvSize, probeHalfTexel, hasActorProbes }: MapActorProbeUniforms,
    noise: SmokeNoiseTextures,
  ) {
    this.material = new ShaderMaterial({ vertexShader, fragmentShader,
      uniforms: { mapOutputLinear, toneCurve, toneRange, sunDirection, sunColor, actorProbes, probeOrigin, probeInvSize,
        probeHalfTexel, hasActorProbes, smokeNoise: { value: noise.volume }, smokeDither: { value: noise.dither }, ...this.uniform, ...this.bullets.uniforms },
      glslVersion: GLSL3, side: BackSide, transparent: true, depthWrite: false, depthTest: false });
    this.mesh = new Mesh(this.geometry, this.material);
    this.mesh.onBeforeRender = (renderer) => { renderer.getCurrentViewport(this.uniform.smokeViewport.value); };
    this.texture.format = RGBAFormat;
    this.texture.type = UnsignedByteType;
    this.texture.magFilter = LinearFilter;
    this.texture.minFilter = LinearFilter;
    this.geometry.boundingSphere = new Sphere();
    this.mesh.renderOrder = 31;
  }

  setLightProbes(probes: readonly MapLightProbe[] | null, center: Point3): void {
    const position = this.lightCenter;
    if (this.lightProbes === probes && position.x === center[0] && position.y === center[1] && position.z === center[2]) return;
    this.lightProbes = probes;
    position.fromArray(center);
    this.uniform.hasSmokeLightGrid.value = Boolean(probes?.length);
    if (!probes?.length) return;
    const data = smokeLightField(probes, center);
    if (this.lightGrid === null) {
      this.lightGrid = new Data3DTexture(data, EDGE, EDGE, EDGE);
      this.lightGrid.type = HalfFloatType;
      this.lightGrid.format = RGBAFormat;
      this.lightGrid.magFilter = this.lightGrid.minFilter = LinearFilter;
      this.uniform.smokeLightGrid.value = this.lightGrid;
    }
    this.lightGrid.image.data = data;
    this.lightGrid.needsUpdate = true;
  }

  setNoise(noise: SmokeNoiseTextures): void {
    this.material.uniforms['smokeNoise']!.value = noise.volume;
    this.material.uniforms['smokeDither']!.value = noise.dither;
  }

  get fieldMix(): number { return this.uniform.fieldMix.value; }

  setBlastLight(blast: SmokeBlastLight | null): void {
    const light = this.uniform.blastLight.value;
    light.w = 0;
    if (blast !== null && this.uniform.hasSmokeLightGrid.value) {
      const centre = this.mesh.position;
      const x = blast.position[0] - centre.x;
      const y = blast.position[2] - centre.y;
      const z = -blast.position[1] - centre.z;
      const low = this.uniform.occupiedMin.value;
      const high = this.uniform.occupiedMax.value;
      const dx = Math.max(low.x - x, x - high.x, 0);
      const dz = Math.max(low.z - z, z - high.z, 0);
      const ceiling = 104 - 4 * blast.cover;
      if (dx * dx + dz * dz < 260 ** 2 && low.y < y + ceiling) {
        light.set(x, y, z, 1);
        this.uniform.blastOptics.value.set(blast.direct, blast.ambient, 66 - 11 * blast.cover, ceiling);
      }
    }
  }
  get voxelRuns(): SmokeVoxelRuns | null { return this.previous; }
  get densityTexture(): Data3DTexture { return this.texture; }
  setBulletTraces(traces: readonly ReplayBulletTrace[], tick: number, tickRate: number, born: number): void {
    this.bullets.set(traces, tick, tickRate, born, this.mesh.position, this.uniform.occupiedMin.value, this.uniform.occupiedMax.value);
  }
  get voxelCells(): Readonly<Uint8Array> { return this.cells; }
  get opacity(): number { return this.uniform.opacity.value; }

  set(sample: SmokeFieldSample, opacity: number, age: number, color: Point3 | undefined, opticalRuns: SmokeVoxelRuns): void {
    this.uniform.opacity.value = opacity;
    this.uniform.smokeAge.value = age;
    this.uniform.smokeClock.value = sample.serverSeconds;
    if (color !== this.previousColor) {
      this.previousColor = color;
      this.uniform.smokeTint.value.fromArray(color === undefined ? DEFAULT_VOLUME_TINT : smokeTint(color));
      if (color !== undefined) this.uniform.smokeTint.value.multiplyScalar(VOLUME_BRIGHTNESS);
      const dye = this.uniform.smokeDye.value;
      if (color === undefined) dye.fromArray(DEFAULT_VOLUME_TINT);
      else if (luminance(color) === 0) dye.fromArray(NO_TINT);
      else dye.fromArray(color).multiplyScalar(1 / 255);
    }
    this.uniform.fieldMix.value = sample.blend;
    if (opticalRuns !== this.previous) {
      this.previous = opticalRuns;
      this.cells.fill(0);
      for (const [start, length, value] of opticalRuns) this.cells.fill(value, start, start + length);
    }
    const previous = sample.previous, current = sample.current;
    this.mesh.visible = opacity > 0 && ((sample.blend < 1 && previous.expanded.length > 0) || current.expanded.length > 0);
    if (this.sample?.previous.core === previous.core && this.sample.previous.expanded === previous.expanded
      && this.sample.current.core === current.core && this.sample.current.expanded === current.expanded) return;
    this.sample = sample;
    this.history.fill(0);
    const channels = [previous.expanded, current.expanded, previous.core, current.core];
    for (const [channel, spans] of channels.entries()) {
      for (const [start, length, value] of spans) {
        for (let i = start; i < start + length; i++) this.history[4 * i + channel] = value;
      }
    }
    this.texture.needsUpdate = true;
    const runs = [...previous.expanded, ...current.expanded];
    if (!runs.length) return;
    writeSmokeBrickMask(this.uniform.occupiedBricks.value, runs);
    let minX = EDGE, minY = EDGE, minZ = EDGE;
    let maxX = 0, maxY = 0, maxZ = 0;
    for (const [start, length] of runs) {
      const end = start + length - 1;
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
    this.lightGrid?.dispose();
  }
}
