import {
  Data3DTexture, DataTexture, FloatType, LinearFilter, RedFormat, RGBFormat, RGBAFormat, UnsignedInt5999Type, Vector3,
} from 'three';
import {
  Break, If, Loop, all, clamp, dot, equal, float, int, ivec2, select, texture, texture3D,
  textureLoad, uniform, vec3, vec4,
} from 'three/tsl';
import type { Node, Texture3DNode, TextureNode, UniformNode } from 'three/webgpu';

import type { MapLightProbe } from '../../data/mapSceneBinary';

const ACTOR_PROBE_BOX_TEXEL = {
  axisRow0: 0,
  axisRow1: 1,
  axisRow2: 2,
  extents: 3,
  atlasOffset: 4,
  dimensions: 5,
} as const;

const ACTOR_PROBE_CONFIG = {
  cubeFaceCount: 6,
  cubeGridColumns: 3,
  cubeGridRows: 2,
  boxTexels: 6,
  floatsPerTexel: 4,
  floatsPerBox: 6 * 4,
  packSearchGrid: [1, 2, 3, 4] as const,
  legacyIrradianceScale: 4.0,
  fallbackIrradiance: 0.5,
  initialNearestDistanceSq: 1e30,
  opaqueByte: 255,
} as const;

const PLACEHOLDER_ACTOR_PROBES = (() => {
  const tex = new Data3DTexture(new Uint8Array([0, 0, 0, ACTOR_PROBE_CONFIG.opaqueByte]), 1, 1, 1);
  tex.minFilter = tex.magFilter = LinearFilter;
  tex.needsUpdate = true;
  return tex;
})();
const PLACEHOLDER_PROBE_CUBE = (() => {
  const tex = new Data3DTexture(new Uint32Array([0]), 1, 1, 1);
  tex.format = RGBFormat;
  tex.type = UnsignedInt5999Type;
  tex.minFilter = tex.magFilter = LinearFilter;
  tex.needsUpdate = true;
  return tex;
})();
const PLACEHOLDER_PROBE_SUN = (() => {
  const tex = new Data3DTexture(new Uint8Array([ACTOR_PROBE_CONFIG.opaqueByte]), 1, 1, 1);
  tex.format = RedFormat;
  tex.minFilter = tex.magFilter = LinearFilter;
  tex.needsUpdate = true;
  return tex;
})();
const PLACEHOLDER_PROBE_BOXES = (() => {
  const tex = new DataTexture(
    new Float32Array(ACTOR_PROBE_CONFIG.floatsPerBox),
    ACTOR_PROBE_CONFIG.boxTexels,
    1,
    RGBAFormat,
    FloatType,
  );
  tex.needsUpdate = true;
  return tex;
})();

export interface DirectionalActorProbeUniforms {
  readonly actorProbes: Texture3DNode;
  readonly probeOrigin: UniformNode<'vec3', Vector3>;
  readonly probeInvSize: UniformNode<'vec3', Vector3>;
  readonly probeHalfTexel: UniformNode<'vec3', Vector3>;
  readonly hasActorProbes: UniformNode<'bool', boolean>;
  readonly actorProbeCube: Texture3DNode;
  readonly actorProbeSun: Texture3DNode;
  readonly actorProbeBoxes: TextureNode;
  readonly actorProbeFaceSize: UniformNode<'vec3', Vector3>;
  readonly actorProbeBoxCount: UniformNode<'int', number>;
}

export type MapActorProbeUniforms = DirectionalActorProbeUniforms;

/** Uniform TSL nodes shared by the actors, foliage, ambient cables, and voxel smoke of one renderer. */
export function createDirectionalActorProbeUniforms(): DirectionalActorProbeUniforms {
  return {
    actorProbes: texture3D(PLACEHOLDER_ACTOR_PROBES),
    probeOrigin: uniform(new Vector3()),
    probeInvSize: uniform(new Vector3()),
    probeHalfTexel: uniform(new Vector3()),
    hasActorProbes: uniform(false),
    actorProbeCube: texture3D(PLACEHOLDER_PROBE_CUBE),
    actorProbeSun: texture3D(PLACEHOLDER_PROBE_SUN),
    actorProbeBoxes: texture(PLACEHOLDER_PROBE_BOXES),
    actorProbeFaceSize: uniform(new Vector3(1, 1, 1)),
    actorProbeBoxCount: uniform(0, 'int'),
  };
}

type Placement = { x: number; y: number; z: number; index: number; probe: MapLightProbe };

/**
 * Pack whole boxes into depth layers. All six faces share a layout; clamping
 * to the outer texel centres isolates neighboring volumes without gutters.
 */
function packBoxes(probes: readonly MapLightProbe[]) {
  const sorted = probes.map((probe, index) => ({ probe, index }))
    .toSorted((a, b) => b.probe.dimensions[2] - a.probe.dimensions[2] || b.probe.dimensions[1] - a.probe.dimensions[1]);
  const width = Math.max(...probes.map(({ dimensions }) => dimensions[0]));
  const height = Math.max(...probes.map(({ dimensions }) => dimensions[1]));
  let best: { size: [number, number, number]; cells: number; placements: Placement[] } | undefined;
  for (const columns of ACTOR_PROBE_CONFIG.packSearchGrid) for (const rows of ACTOR_PROBE_CONFIG.packSearchGrid) {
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

const loadedVolumes = new WeakMap<DirectionalActorProbeUniforms, readonly MapLightProbe[]>();

/** The world figures, foliage, and in-eye pass borrow the same map-owned textures. */
export function setActorLightProbeVolume(
  uniforms: DirectionalActorProbeUniforms,
  probes: readonly MapLightProbe[] | null,
): void {
  if (probes?.length && loadedVolumes.get(uniforms) === probes) return;
  if (!probes?.length && uniforms.actorProbeBoxCount.value === 0) return;
  if (uniforms.actorProbeCube.value !== PLACEHOLDER_PROBE_CUBE) uniforms.actorProbeCube.value.dispose();
  if (uniforms.actorProbeSun.value !== PLACEHOLDER_PROBE_SUN) uniforms.actorProbeSun.value.dispose();
  if (uniforms.actorProbeBoxes.value !== PLACEHOLDER_PROBE_BOXES) uniforms.actorProbeBoxes.value.dispose();
  uniforms.actorProbeCube.value = PLACEHOLDER_PROBE_CUBE;
  uniforms.actorProbeSun.value = PLACEHOLDER_PROBE_SUN;
  uniforms.actorProbeBoxes.value = PLACEHOLDER_PROBE_BOXES;
  uniforms.actorProbeFaceSize.value.set(1, 1, 1);
  uniforms.actorProbeBoxCount.value = 0;
  loadedVolumes.delete(uniforms);
  if (!probes?.length) return;

  const { cubeFaceCount, cubeGridColumns, cubeGridRows, boxTexels, floatsPerTexel, floatsPerBox } = ACTOR_PROBE_CONFIG;
  const { size: [width, height, depth], cells, placements } = packBoxes(probes);
  const cube = new Uint32Array(cells * cubeFaceCount);
  const sun = new Uint8Array(cells);
  const boxes = new Float32Array(probes.length * floatsPerBox);
  for (const { x, y, z, index, probe } of placements) {
    const [nx, ny, nz] = probe.dimensions;
    const offset = index * floatsPerBox;
    for (const [axis, row] of probe.rows.entries()) {
      const min = probe.mins[axis]! * probe.scales[axis]!;
      const extent = (probe.maxs[axis]! - probe.mins[axis]!) * probe.scales[axis]!;
      const origin = row[0] * probe.origin[0] + row[1] * probe.origin[1] + row[2] * probe.origin[2];
      boxes.set(
        [row[0] / extent, row[1] / extent, row[2] / extent, -(min + origin) / extent],
        offset + (ACTOR_PROBE_BOX_TEXEL.axisRow0 + axis) * floatsPerTexel,
      );
      boxes[offset + ACTOR_PROBE_BOX_TEXEL.extents * floatsPerTexel + axis] = Math.abs(extent);
    }
    boxes.set([x, y, z], offset + ACTOR_PROBE_BOX_TEXEL.atlasOffset * floatsPerTexel);
    boxes.set([nx, ny, nz], offset + ACTOR_PROBE_BOX_TEXEL.dimensions * floatsPerTexel);
    for (let k = 0; k < nz; k++) for (let j = 0; j < ny; j++) {
      const row = x + width * (y + j + height * (z + k));
      const from = nx * (j + ny * k);
      if (probe.sun.length === 1) sun.fill(probe.sun[0]!, row, row + nx);
      else sun.set(probe.sun.subarray(from, from + nx), row);
      for (let face = 0; face < cubeFaceCount; face++) {
        const dest = x
          + (face % cubeGridColumns) * width
          + cubeGridColumns * width * (y + j + ((face >= cubeGridColumns ? 1 : 0) + cubeGridRows * (z + k)) * height);
        for (let i = 0; i < nx; i++) cube[dest + i] = probe.irradiance[(from + i) * cubeFaceCount + face]!;
      }
    }
  }
  const irradiance = new Data3DTexture(cube, width * cubeGridColumns, height * cubeGridRows, depth);
  irradiance.format = RGBFormat;
  irradiance.type = UnsignedInt5999Type;
  const visibility = new Data3DTexture(sun, width, height, depth);
  visibility.format = RedFormat;
  for (const tex of [irradiance, visibility]) {
    tex.minFilter = tex.magFilter = LinearFilter;
    tex.needsUpdate = true;
  }
  const metadata = new DataTexture(boxes, boxTexels, probes.length, RGBAFormat, FloatType);
  metadata.needsUpdate = true;
  uniforms.actorProbeFaceSize.value.set(width, height, depth);
  uniforms.actorProbeCube.value = irradiance;
  uniforms.actorProbeSun.value = visibility;
  uniforms.actorProbeBoxes.value = metadata;
  uniforms.actorProbeBoxCount.value = probes.length;
  loadedVolumes.set(uniforms, probes);
}

/** Samples the coarse legacy 3D actor probe grid in Three world coordinates. */
export function tslSampleActorProbe(
  worldPosNode: Node<'vec3'>,
  uniforms: DirectionalActorProbeUniforms,
): Node<'vec4'> {
  const source = vec3(worldPosNode.x, worldPosNode.z.negate(), worldPosNode.y);
  const uvw = source.sub(uniforms.probeOrigin).mul(uniforms.probeInvSize).add(uniforms.probeHalfTexel);
  return uniforms.actorProbes.sample(uvw).level(float(0)).rgba;
}

/** Decodes legacy actor probe RGB to linear irradiance. */
export function tslActorProbeIrradiance(probeNode: Node<'vec4'>): Node<'vec3'> {
  return probeNode.rgb.mul(probeNode.rgb).mul(ACTOR_PROBE_CONFIG.legacyIrradianceScale);
}

/**
 * Samples the packed 6-face directional ambient cube volumes (`actorProbeCube` +
 * `actorProbeSun`) at `worldPosNode` along `worldNormalNode`.
 */
export function tslSampleDirectionalActorProbe(
  worldPosNode: Node<'vec3'>,
  worldNormalNode: Node<'vec3'>,
  uniforms: DirectionalActorProbeUniforms,
): Node<'vec4'> {
  const boxTexel = (index: Node<'int'>, column: number): Node<'vec4'> =>
    textureLoad(uniforms.actorProbeBoxes, ivec2(int(column), index), int(0));

  const p = vec4(worldPosNode.x, worldPosNode.z.negate(), worldPosNode.y, 1.0);
  const selected = int(0).toVar();
  const boxUv = vec3(0.0).toVar();
  const nearest = float(ACTOR_PROBE_CONFIG.initialNearestDistanceSq).toVar();

  Loop({ start: int(0), end: uniforms.actorProbeBoxCount, type: 'int', condition: '<' }, ({ i }) => {
    const q = vec3(
      dot(p, boxTexel(i, ACTOR_PROBE_BOX_TEXEL.axisRow0)),
      dot(p, boxTexel(i, ACTOR_PROBE_BOX_TEXEL.axisRow1)),
      dot(p, boxTexel(i, ACTOR_PROBE_BOX_TEXEL.axisRow2)),
    );
    const outside = q.sub(clamp(q, 0.0, 1.0)).toVar();
    If(all(equal(outside, vec3(0.0))), () => {
      selected.assign(i);
      boxUv.assign(q);
      Break();
    });
    outside.mulAssign(boxTexel(i, ACTOR_PROBE_BOX_TEXEL.extents).xyz);
    const distanceSquared = dot(outside, outside);
    If(distanceSquared.lessThan(nearest), () => {
      nearest.assign(distanceSquared);
      selected.assign(i);
      boxUv.assign(q);
    });
  });

  const size = boxTexel(selected, ACTOR_PROBE_BOX_TEXEL.dimensions).xyz;
  const texel = boxTexel(selected, ACTOR_PROBE_BOX_TEXEL.atlasOffset).xyz.add(clamp(boxUv.mul(size), vec3(0.5), size.sub(0.5)));
  const n = vec3(worldNormalNode.x, worldNormalNode.z.negate(), worldNormalNode.y);
  const faceSize = uniforms.actorProbeFaceSize;
  const negative = vec3(
    select(n.x.lessThan(0.0), faceSize.y, float(0.0)),
    select(n.y.lessThan(0.0), faceSize.y, float(0.0)),
    select(n.z.lessThan(0.0), faceSize.y, float(0.0)),
  );
  const invSize = vec3(1.0).div(faceSize.mul(vec3(ACTOR_PROBE_CONFIG.cubeGridColumns, ACTOR_PROBE_CONFIG.cubeGridRows, 1.0)));
  const cx = uniforms.actorProbeCube.sample(texel.add(vec3(0.0, negative.x, 0.0)).mul(invSize)).level(float(0)).rgb;
  const cy = uniforms.actorProbeCube.sample(texel.add(vec3(faceSize.x, negative.y, 0.0)).mul(invSize)).level(float(0)).rgb;
  const cz = uniforms.actorProbeCube.sample(texel.add(vec3(faceSize.x.mul(2.0), negative.z, 0.0)).mul(invSize)).level(float(0)).rgb;
  const sun = uniforms.actorProbeSun.sample(texel.div(faceSize)).level(float(0)).r;
  const irradiance = cx.mul(n.x).mul(n.x).add(cy.mul(n.y).mul(n.y)).add(cz.mul(n.z).mul(n.z));
  return vec4(irradiance, sun);
}

/**
 * Evaluates directional actor probe lighting in Three world coordinates.
 * RGB is linear irradiance; alpha is baked visibility to the map sun.
 */
export function tslEvaluateDirectionalActorProbe(
  worldPosNode: Node<'vec3'>,
  worldNormalNode: Node<'vec3'>,
  uniforms: DirectionalActorProbeUniforms,
): Node<'vec4'> {
  const { fallbackIrradiance } = ACTOR_PROBE_CONFIG;
  const lighting = vec4(fallbackIrradiance, fallbackIrradiance, fallbackIrradiance, 1.0).toVar();
  If(uniforms.actorProbeBoxCount.greaterThan(int(0)), () => {
    lighting.assign(tslSampleDirectionalActorProbe(worldPosNode, worldNormalNode, uniforms));
  }).ElseIf(uniforms.hasActorProbes, () => {
    const probe = tslSampleActorProbe(worldPosNode, uniforms);
    lighting.assign(vec4(tslActorProbeIrradiance(probe), probe.a));
  });
  return lighting;
}
