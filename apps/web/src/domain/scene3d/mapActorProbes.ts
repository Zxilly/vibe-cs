import {
  Data3DTexture, DataTexture, FloatType, LinearFilter, RedFormat, RGBFormat, RGBAFormat, UnsignedInt5999Type, Vector3,
} from 'three';

import type { MapLightProbe } from '../../data/mapSceneBinary';

/** Uniform objects shared by the actors and voxel smoke of one renderer. */
export function mapActorProbeUniforms() {
  return {
    actorProbes: { value: null as Data3DTexture | null },
    probeOrigin: { value: new Vector3() },
    probeInvSize: { value: new Vector3() },
    probeHalfTexel: { value: new Vector3() },
    hasActorProbes: { value: false },
    actorProbeCube: { value: null as Data3DTexture | null },
    actorProbeSun: { value: null as Data3DTexture | null },
    actorProbeBoxes: { value: null as DataTexture | null },
    actorProbeFaceSize: { value: new Vector3() },
    actorProbeBoxCount: { value: 0 },
  };
}

export type MapActorProbeUniforms = ReturnType<typeof mapActorProbeUniforms>;

type Placement = { x: number; y: number; z: number; index: number; probe: MapLightProbe };

/** Pack whole boxes into depth layers. All six faces share a layout; clamping
 * to the outer texel centres isolates neighboring volumes without gutters. */
function packBoxes(probes: readonly MapLightProbe[]) {
  const sorted = probes.map((probe, index) => ({ probe, index }))
    .toSorted((a, b) => b.probe.dimensions[2] - a.probe.dimensions[2] || b.probe.dimensions[1] - a.probe.dimensions[1]);
  const width = Math.max(...probes.map(({ dimensions }) => dimensions[0]));
  const height = Math.max(...probes.map(({ dimensions }) => dimensions[1]));
  let best: { size: [number, number, number]; cells: number; placements: Placement[] } | undefined;
  for (const columns of [1, 2, 3, 4]) for (const rows of [1, 2, 3, 4]) {
    let x = 0, y = 0, z = 0, shelf = 0, layer = 0, usedX = 0, usedY = 0;
    const placements: Placement[] = [];
    for (const { probe, index } of sorted) {
      const [nx, ny, nz] = probe.dimensions;
      if (x + nx > width * columns) {
        x = 0;
        y += shelf;
        shelf = 0;
      }
      if (y + ny > height * rows) {
        x = y = shelf = 0;
        z += layer;
        layer = 0;
      }
      placements.push({ x, y, z, index, probe });
      x += nx;
      shelf = Math.max(shelf, ny);
      layer = Math.max(layer, nz);
      usedX = Math.max(usedX, x);
      usedY = Math.max(usedY, y + shelf);
    }
    const depth = z + layer;
    const cells = usedX * usedY * depth;
    if (best === undefined || cells < best.cells) best = { size: [usedX, usedY, depth], cells, placements };
  }
  return best!;
}

const loadedVolumes = new WeakMap<MapActorProbeUniforms, readonly MapLightProbe[]>();

/** The world figures and the in-eye pass borrow the same map-owned textures. */
export function setActorLightProbeVolume(uniforms: MapActorProbeUniforms, probes: readonly MapLightProbe[] | null): void {
  if (probes?.length && loadedVolumes.get(uniforms) === probes) return;
  if (!probes?.length && uniforms.actorProbeBoxCount.value === 0) return;
  uniforms.actorProbeCube.value?.dispose();
  uniforms.actorProbeSun.value?.dispose();
  uniforms.actorProbeBoxes.value?.dispose();
  uniforms.actorProbeCube.value = uniforms.actorProbeSun.value = uniforms.actorProbeBoxes.value = null;
  uniforms.actorProbeBoxCount.value = 0;
  loadedVolumes.delete(uniforms);
  if (!probes?.length) return;

  const { size: [width, height, depth], cells, placements } = packBoxes(probes);
  const cube = new Uint32Array(cells * 6);
  const sun = new Uint8Array(cells);
  const boxes = new Float32Array(probes.length * 24);
  for (const { x, y, z, index, probe } of placements) {
    const [nx, ny, nz] = probe.dimensions;
    const offset = index * 24;
    for (const [axis, row] of probe.rows.entries()) {
      const min = probe.mins[axis]! * probe.scales[axis]!;
      const extent = (probe.maxs[axis]! - probe.mins[axis]!) * probe.scales[axis]!;
      const origin = row[0] * probe.origin[0] + row[1] * probe.origin[1] + row[2] * probe.origin[2];
      boxes.set([row[0] / extent, row[1] / extent, row[2] / extent, -(min + origin) / extent], offset + axis * 4);
      boxes[offset + 12 + axis] = Math.abs(extent);
    }
    boxes.set([x, y, z], offset + 16);
    boxes.set([nx, ny, nz], offset + 20);
    for (let k = 0; k < nz; k++) for (let j = 0; j < ny; j++) {
      const row = x + width * (y + j + height * (z + k));
      const from = nx * (j + ny * k);
      if (probe.sun.length === 1) sun.fill(probe.sun[0]!, row, row + nx);
      else sun.set(probe.sun.subarray(from, from + nx), row);
      for (let face = 0; face < 6; face++) {
        const dest = x + (face % 3) * width + 3 * width * (y + j + ((face >= 3 ? 1 : 0) + 2 * (z + k)) * height);
        for (let i = 0; i < nx; i++) cube[dest + i] = probe.irradiance[(from + i) * 6 + face]!;
      }
    }
  }
  const irradiance = new Data3DTexture(cube, width * 3, height * 2, depth);
  irradiance.format = RGBFormat;
  irradiance.type = UnsignedInt5999Type;
  const visibility = new Data3DTexture(sun, width, height, depth);
  visibility.format = RedFormat;
  for (const texture of [irradiance, visibility]) {
    texture.minFilter = texture.magFilter = LinearFilter;
    texture.needsUpdate = true;
  }
  const metadata = new DataTexture(boxes, 6, probes.length, RGBAFormat, FloatType);
  metadata.needsUpdate = true;
  uniforms.actorProbeFaceSize.value.set(width, height, depth);
  uniforms.actorProbeCube.value = irradiance;
  uniforms.actorProbeSun.value = visibility;
  uniforms.actorProbeBoxes.value = metadata;
  uniforms.actorProbeBoxCount.value = probes.length;
  loadedVolumes.set(uniforms, probes);
}

export const MAP_ACTOR_PROBES = `
uniform highp sampler3D actorProbes;
uniform vec3 probeOrigin;
uniform vec3 probeInvSize;
uniform vec3 probeHalfTexel;
uniform bool hasActorProbes;

vec4 sampleActorProbe(vec3 world) {
  vec3 source = vec3(world.x, -world.z, world.y);
  return texture(actorProbes, (source - probeOrigin) * probeInvSize + probeHalfTexel);
}

vec3 actorProbeIrradiance(vec4 probe) {
  return probe.rgb * probe.rgb * 4.0;
}
`;

export const DIRECTIONAL_ACTOR_PROBES = `
uniform highp sampler3D actorProbeCube;
uniform highp sampler3D actorProbeSun;
uniform highp sampler2D actorProbeBoxes;
uniform vec3 actorProbeFaceSize;
uniform int actorProbeBoxCount;

vec4 actorProbeBox(int index, int column) {
  return texelFetch(actorProbeBoxes, ivec2(column, index), 0);
}

vec4 sampleDirectionalActorProbe(vec3 worldPos, vec3 worldNormal) {
  vec4 p = vec4(worldPos.x, -worldPos.z, worldPos.y, 1.0);
  int selected = 0;
  vec3 uv = vec3(0.0);
  float nearest = 1e30;
  for (int i = 0; i < actorProbeBoxCount; i++) {
    vec3 q = vec3(dot(p, actorProbeBox(i, 0)), dot(p, actorProbeBox(i, 1)), dot(p, actorProbeBox(i, 2)));
    vec3 outside = q - clamp(q, 0.0, 1.0);
    if (all(equal(outside, vec3(0.0)))) {
      selected = i;
      uv = q;
      break;
    }
    outside *= actorProbeBox(i, 3).xyz;
    float distanceSquared = dot(outside, outside);
    if (distanceSquared < nearest) {
      nearest = distanceSquared;
      selected = i;
      uv = q;
    }
  }
  vec3 size = actorProbeBox(selected, 5).xyz;
  vec3 texel = actorProbeBox(selected, 4).xyz + clamp(uv * size, vec3(0.5), size - 0.5);
  vec3 n = vec3(worldNormal.x, -worldNormal.z, worldNormal.y);
  vec3 negative = mix(vec3(0.0), vec3(actorProbeFaceSize.y), lessThan(n, vec3(0.0)));
  vec3 invSize = 1.0 / (actorProbeFaceSize * vec3(3.0, 2.0, 1.0));
  vec3 cx = texture(actorProbeCube, (texel + vec3(0.0, negative.x, 0.0)) * invSize).rgb;
  vec3 cy = texture(actorProbeCube, (texel + vec3(actorProbeFaceSize.x, negative.y, 0.0)) * invSize).rgb;
  vec3 cz = texture(actorProbeCube, (texel + vec3(2.0 * actorProbeFaceSize.x, negative.z, 0.0)) * invSize).rgb;
  float sun = texture(actorProbeSun, texel / actorProbeFaceSize).r;
  return vec4(cx * n.x * n.x + cy * n.y * n.y + cz * n.z * n.z, sun);
}

// RGB is linear irradiance; alpha is baked visibility to the map sun.
vec4 evaluateDirectionalActorProbe(vec3 worldPos, vec3 worldNormal) {
  vec4 lighting = vec4(0.5, 0.5, 0.5, 1.0);
  if (actorProbeBoxCount > 0) {
    lighting = sampleDirectionalActorProbe(worldPos, worldNormal);
  } else if (hasActorProbes) {
    vec4 probe = sampleActorProbe(worldPos);
    lighting = vec4(actorProbeIrradiance(probe), probe.a);
  }
  return lighting;
}
`;
