import {
  Camera, Color, Group, InstancedMesh, PerspectiveCamera, Scene, Vector4,
  type BufferGeometry, type Mesh, type Vector2, type Vector3,
} from 'three';
import {
  WGSLNodeBuilder, WebGPURenderer, type MeshBasicNodeMaterial, type TextureNode, type UniformNode,
} from 'three/webgpu';
import { expect, it, vi } from 'vitest';

import {
  MapAmbientEffectsRenderer, ropeCatenary, sampleMapWind,
  type MapAmbientBundle, type MapParticleEmitter, type MapRopeSegment, type MapWind,
} from './mapAmbientEffects';
import { isNodeMaterial } from './tslCommon';

const rope: MapRopeSegment = {
  start: [1, 2, 3], end: [121, 2, 19], width: 1.2, slack: 0.75, subdivisions: 12,
  color: [1, 0.5, 0.3], material: 'materials/cable/csgo_cable_tintable.vmat', radius_scales: [[1, 2], [2, 3]],
  node_colors: [[1, 1, 1], [0.5, 1, 0.7]],
};
const wind: MapWind = {
  direction: [0, 1, 0], min_speed: 12, max_speed: 12, gust_interval: [3, 5],
  gust_speed: [28, 28], gust_duration: 2,
};
const rain: MapParticleEmitter = {
  kind: 'rain', position: [25, 50, 100], angles: [0, 0, 0], scale: [1, 1, 1],
  effect_name: 'particles/rain_fx/rain_volume.vpcf_c', bounds: [[-20, -30, -40], [20, 30, 40]],
  velocity: [15, 20, -300], tint: [1, 1, 1], start_active: true,
  texture: 'materials/particle/glow_square_01_edgeblur.vtex', snapshot: null,
};

type RopeMesh = Mesh<BufferGeometry, MeshBasicNodeMaterial>;
type ParticleMesh = InstancedMesh<BufferGeometry, MeshBasicNodeMaterial>;
interface RopeMeta {
  readonly seconds: UniformNode<'float', number>;
  readonly windSpeed: UniformNode<'float', number>;
  readonly windDirection: UniformNode<'vec3', Vector3>;
  readonly viewportSize: UniformNode<'vec2', Vector2>;
}
interface ParticleMeta {
  readonly seconds: UniformNode<'float', number>;
  readonly windSpeed: UniformNode<'float', number>;
  readonly windDirection: UniformNode<'vec3', Vector3>;
  readonly spriteMasks: TextureNode;
}

const arrays = (mesh: Mesh) =>
  Object.fromEntries(Object.entries(mesh.geometry.attributes).map(([key, attribute]) => [key, Array.from(attribute.array)]));
const modes = (mesh: ParticleMesh) => new Set(arrays(mesh)['sourceMode']!.filter((_, index) => index % 4 === 3));
const styled = (style: string, fields: Record<string, unknown> = {}): MapParticleEmitter => ({
  ...rain, kind: 'other', effect_name: `particles/${style}.vpcf`, texture: '#vpcf1=' + JSON.stringify({
    layers: [{ style, ...fields }],
  }),
});

function compileWgsl(mesh: Mesh<BufferGeometry, MeshBasicNodeMaterial>): { vertexShader: string; fragmentShader: string } {
  const renderer = new WebGPURenderer({ canvas: { width: 1, height: 1, style: {} } as unknown as HTMLCanvasElement });
  const r = renderer as unknown as {
    hasFeature: () => boolean;
    backend: { renderer: unknown; device: { limits: { maxUniformBufferBindingSize: number } } };
  };
  r.hasFeature = () => true;
  r.backend.renderer = renderer;
  r.backend.device = { limits: { maxUniformBufferBindingSize: 65536 } };
  const builder = new WGSLNodeBuilder(mesh, renderer) as unknown as {
    camera: PerspectiveCamera;
    build(): void;
    vertexShader: string;
    fragmentShader: string;
  };
  builder.camera = new PerspectiveCamera();
  builder.build();
  return { vertexShader: builder.vertexShader, fragmentShader: builder.fragmentShader };
}

it('fits a hanging catenary with unequal endpoint heights, preserving both anchors', () => {
  const horizontal = 120, rise = 16, slack = 0.75;
  const { q, offset, scale } = ropeCatenary(horizontal, rise, slack);
  const at = (t: number) => scale * (Math.cosh(offset + q * (2 * t - 1)) - Math.cosh(offset - q));
  const arc = scale * (Math.sinh(offset + q) - Math.sinh(offset - q));
  expect(at(0)).toBeCloseTo(0);
  expect(at(1)).toBeCloseTo(rise, 4);
  expect(at(0.5)).toBeLessThan(rise * 0.5 - 4);
  expect(arc).toBeCloseTo(Math.hypot(horizontal, rise) + horizontal * slack * 0.014, 4);
  expect(ropeCatenary(horizontal, rise, 0).q).toBe(0);
  expect(ropeCatenary(0, 15, slack).q).toBe(0);
});

it('batches spans with Source-space endpoints, radius scales, bounded indices, and compiles rope WGSL', () => {
  const renderer = new MapAmbientEffectsRenderer({ emitters: [], wind, ropes: [
    rope, { ...rope, start: [20, 2, 8], end: [20, 2, 80], subdivisions: 1 },
    { ...rope, end: rope.start },
  ] });
  // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- renderer.root only holds the rope mesh MapAmbientEffectsRenderer builds; downcast from Object3D to inspect it
  const [mesh] = renderer.root.children as RopeMesh[];
  expect(renderer.root.children).toHaveLength(1);
  expect(isNodeMaterial(mesh!.material)).toBe(true);
  const position = mesh!.geometry.getAttribute('position');
  const index = mesh!.geometry.getIndex()!;
  expect(position.count).toBe((13 + 2) * 2);
  expect(index.count).toBe((12 + 1) * 6);
  expect(Math.max(...index.array)).toBeLessThan(position.count);
  expect(Array.from(position.array.slice(0, 3))).toEqual([1, 3, -2]);
  expect(Array.from(position.array.slice(12 * 2 * 3, 12 * 2 * 3 + 3))).toEqual([121, 19, -2]);
  const radius = mesh!.geometry.getAttribute('cable');
  expect(radius.getX(0)).toBeCloseTo(0.6);
  expect(radius.getY(12 * 2)).toBeCloseTo(1.8);
  const color = mesh!.geometry.getAttribute('cableColor');
  expect(color.getX(12 * 2)).toBeLessThan(color.getX(0));
  expect(color.getY(12 * 2)).toBe(color.getY(0));
  expect(mesh!.geometry.boundingSphere!.radius).toBeGreaterThan(60);
  const meta = mesh!.material.userData['ambientRope'] as RopeMeta;
  expect(meta.windDirection.value.toArray()).toEqual([0, 0, -1]);
  const wgsl = compileWgsl(mesh!);
  expect(wgsl.vertexShader).toContain('0.65');
  expect(wgsl.fragmentShader).toContain('discard');
  renderer.dispose();
});

it('calibrates Mirage wires separately from authored heavy cables and uses the current physical viewport', () => {
  const renderer = new MapAmbientEffectsRenderer({ emitters: [], wind: null, ropes: [{
    ...rope, width: 1, radius_scales: [[1, 1], [4, 0.1]], color: [1, 1, 1], node_colors: [[1, 1, 1], [1, 1, 1]],
    material: 'materials/cable/csgo_placeholder_cable.vmat',
  }] });
  // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- renderer.root only holds the rope mesh MapAmbientEffectsRenderer builds; downcast from Object3D to inspect it
  const [mesh] = renderer.root.children as [RopeMesh];
  const data = mesh.geometry.getAttribute('cable');
  expect(data.getX(0)).toBeCloseTo(0.425);
  expect(data.getX(24)).toBeCloseTo(0.65);
  expect(data.getY(24)).toBeCloseTo(0.35);
  expect(data.getX(1)).toBe(-data.getX(0));
  const tint = mesh.geometry.getAttribute('cableColor');
  const [r, g, b] = new Color('#818181').toArray();
  expect(tint.getX(0)).toBeCloseTo(r!, 6);
  expect(tint.getY(0)).toBeCloseTo(g!, 6);
  expect(tint.getZ(0)).toBeCloseTo(b!, 6);
  expect(tint.getW(0)).toBe(0);
  expect(mesh.geometry.getAttribute('cableParameters').getY(0)).toBe(1);
  expect(mesh.material.transparent).toBe(true);
  expect(mesh.material.depthWrite).toBe(false);
  const viewport = new Vector4(6, 8, 1728, 972);
  const gpuStub = { getViewport: (out: Vector4) => out.copy(viewport) } as unknown as WebGPURenderer;
  const scene = new Scene(), camera = new Camera();
  const group = new Group();
  mesh.onBeforeRender(gpuStub as never, scene, camera, mesh.geometry, mesh.material, group);
  const meta = mesh.material.userData['ambientRope'] as RopeMeta;
  expect(meta.viewportSize.value.toArray()).toEqual([1728, 972]);
  viewport.set(0, 0, 640, 360);
  mesh.onBeforeRender(gpuStub as never, scene, camera, mesh.geometry, mesh.material, group);
  expect(meta.viewportSize.value.toArray()).toEqual([640, 360]);
  renderer.dispose();
});

it('pools active weather, foam, steam and dust into one instanced mesh and compiles particle WGSL', () => {
  const emitters: MapParticleEmitter[] = [
    rain,
    ...(['waterfall', 'steam', 'dust_motes', 'dust_fog', 'paper_devil', 'other'] as const)
      .map((kind) => ({ ...rain, kind, effect_name: `particles/${kind}.vpcf`, bounds: null })),
    { ...rain, start_active: false },
  ];
  const renderer = new MapAmbientEffectsRenderer({ ropes: [], wind, emitters });
  expect(renderer.root.children).toHaveLength(1);
  const particles = renderer.root.children[0] as ParticleMesh;
  expect(particles).toBeInstanceOf(InstancedMesh);
  expect(isNodeMaterial(particles.material)).toBe(true);
  expect(particles.material.depthWrite).toBe(false);
  expect(particles.material.forceSinglePass).toBe(true);
  expect(particles.material.premultipliedAlpha).toBe(true);
  expect(modes(particles)).toEqual(new Set([0, 2, 3, 4, 6, 7, 8]));
  const { sourceMode, speedLife } = arrays(particles);
  expect(sourceMode![0]).toBeGreaterThanOrEqual(5);
  expect(sourceMode![0]).toBeLessThanOrEqual(45);
  expect(speedLife!.slice(0, 3)).toEqual([15, -300, -20]);
  const wgsl = compileWgsl(particles);
  expect(wgsl.vertexShader).toContain('sourceMode');
  expect(wgsl.fragmentShader).toContain('flat');
  renderer.dispose();
});

it('uses authored bounds, density, radius, gravity, color and coverage through the existing texture field', () => {
  const sprite = 'materials/particle/ring.vtex';
  const layer = {
    style: 'rain', texture: sprite, spawn: { shape: 'ring', radius: [8, 8] },
    radius: [2, 2], radiusScale: [0.5, 1.5], life: [3, 3], rate: 12, maxParticles: 2,
    velocity: [[1, 2, 3], [1, 2, 3]], gravity: [0, 2, -10],
    alpha: [0.4, 0.4], color: [[0.5, 0.25, 0.75, 1], [0.5, 0.25, 0.75, 1]], trail: [0.2, 30],
  };
  const emitter = { ...rain, position: [0, 0, 0] as const, texture: sprite + '#vpcf1=' + JSON.stringify({
    layers: [layer], masks: { [sprite]: 'd'.repeat(256) },
  }) };
  const renderer = new MapAmbientEffectsRenderer({ wind, ropes: [], emitters: [emitter] });
  // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- renderer.root only holds the particle mesh MapAmbientEffectsRenderer builds; downcast from Object3D to inspect it
  const [mesh] = renderer.root.children as [ParticleMesh];
  const { sourceMode, speedLife, gravityBounds, shapeSeed, appearance, tint, timingMask } = arrays(mesh);
  expect(mesh.count).toBe(2);
  expect(Math.hypot(sourceMode![0]!, sourceMode![2]!)).toBeCloseTo(8);
  expect(sourceMode![1]).toBe(0);
  expect(speedLife!.slice(0, 4)).toEqual([1, 3, -2, 3]);
  expect(gravityBounds!.slice(0, 3)).toEqual([0, -10, -2]);
  expect(shapeSeed![0]).toBe(2);
  expect(shapeSeed![1]).toBeCloseTo(0.2);
  expect(appearance!.slice(0, 2)).toEqual([0.5, 1.5]);
  const authored = new Color(0.5, 0.25, 0.75).convertSRGBToLinear();
  expect(tint![0]).toBeCloseTo(authored.r);
  expect(tint![1]).toBeCloseTo(authored.g);
  expect(tint![2]).toBeCloseTo(authored.b);
  expect(tint![3]).toBeCloseTo(0.4);
  expect(timingMask![1]).toBe(1);
  const pMeta = mesh.material.userData['ambientParticles'] as ParticleMeta;
  expect((pMeta.spriteMasks.value.image as { data: Uint8Array }).data[256]).toBe(221);
  renderer.dispose();
});

it('places sparse steam on every snapshot row and falls back visibly for unknown or malformed playback', () => {
  const snapshot = [
    { position: [1, 2, 3], color: [1, 1, 1], radius: 4 },
    { position: [9, 7, 5], color: [1, 1, 1], radius: 6 },
  ];
  const emitter = { ...rain, position: [0, 0, 0] as const, kind: 'steam' as const, texture: '#vpcf1=' + JSON.stringify({
    layers: [{ style: 'steam', spawn: { shape: 'snapshot' }, life: [2, 2], rate: 0.25 }], snapshot,
  }) };
  const unknown = { ...rain, kind: 'other' as const, texture: '#vpcf1={"layers":[{"style":"dust","radius":{}}]}',
    effect_name: 'particles/custom/unknown.vpcf' };
  const renderer = new MapAmbientEffectsRenderer({ ropes: [], wind, emitters: [emitter, unknown] });
  // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- renderer.root only holds the particle mesh MapAmbientEffectsRenderer builds; downcast from Object3D to inspect it
  const [mesh] = renderer.root.children as [ParticleMesh];
  const { sourceMode, shapeSeed, timingMask } = arrays(mesh);
  expect(sourceMode!.slice(0, 8)).toEqual([1, 3, -2, 4, 9, 5, -7, 4]);
  expect(shapeSeed![0]).toBe(4);
  expect(shapeSeed![4]).toBe(6);
  expect(timingMask![0]).toBe(0.25);
  expect(timingMask![4]).toBe(0.25);
  expect(modes(mesh)).toEqual(new Set([4, 6]));
  renderer.dispose();
});

it('shares births across renderers and uses referenced control points instead of global tint', () => {
  const layer = {
    style: 'spray', initial: 1, maxParticles: 1, life: [2, 2], radius: [2, 2],
    spawn: { shape: 'box', bounds: [[0, 0, 0], [0, 0, 0]] },
    spawnControlPoint: 2, visibilityControlPoint: 2, colorControl: 3,
    radiusControl: { point: 4, component: 1, remap: [[0, 4], [1, 3]] },
    alphaControl: { point: 4, component: 0 }, alpha: [1, 1],
    noise: { output: [-10, 30], scale: 2, offset: 4 },
    color: [[1, 1, 1, 1], [1, 1, 1, 1]],
  };
  const emitter = { ...rain, texture: '#vpcf1=' + JSON.stringify({
    layers: [layer, { ...layer, style: 'spark', secondary: true, additive: true }],
    controlPoints: { 2: { value: [10, 20, 30], angles: [0, 0, 0] }, 3: { value: [255, 128, 0] }, 4: { value: [0.25, 2, 0] } },
  }) };
  const renderer = new MapAmbientEffectsRenderer({ wind: null, ropes: [], emitters: [emitter] });
  // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- renderer.root only holds the particle mesh MapAmbientEffectsRenderer builds; downcast from Object3D to inspect it
  const [mesh] = renderer.root.children as [ParticleMesh];
  const { sourceMode, controlPoint, shapeSeed, appearance, tint, emissionNoise, additive } = arrays(mesh);
  expect(mesh.count).toBe(2);
  expect(sourceMode!.slice(0, 3)).toEqual([10, 30, -20]);
  expect(sourceMode!.slice(4, 7)).toEqual(sourceMode!.slice(0, 3));
  expect(controlPoint).toEqual([10, 30, -20, 10, 30, -20]);
  expect(shapeSeed![3]).toBe(shapeSeed![7]);
  expect(appearance!.slice(0, 2)).toEqual([2, expect.closeTo(1.4)]);
  expect(tint!.slice(0, 4)).toEqual([1, expect.closeTo(0.21586), 0, 0.25]);
  expect(emissionNoise!.slice(0, 3)).toEqual([expect.closeTo(-1 / 3), 1, 2]);
  expect(additive).toEqual([1, 0]);
  renderer.dispose();
});

it('restores identical GPU inputs for every particle style on pause, reverse and seek', () => {
  const styles = ['rain', 'ripple', 'foam', 'spray', 'steam', 'smoke', 'dust', 'sand', 'leaf', 'spark', 'insect'];
  const bundle: MapAmbientBundle = { wind, ropes: [rope], emitters: styles.map((style) => styled(style)) };
  const renderer = new MapAmbientEffectsRenderer(bundle);
  const other = new MapAmbientEffectsRenderer(bundle);
  const [mesh, particles] = renderer.root.children as [RopeMesh, ParticleMesh];
  const ropeMeta = mesh.material.userData['ambientRope'] as RopeMeta;
  const particleMeta = particles.material.userData['ambientParticles'] as ParticleMeta;
  const input = () => ({
    time: ropeMeta.seconds.value,
    speed: ropeMeta.windSpeed.value,
    curve: arrays(mesh), particles: arrays(particles),
  });
  renderer.update(4);
  const fixed = input();
  expect(fixed.speed).toBe(28);
  expect(modes(particles)).toEqual(new Set(styles.map((_, index) => index)));
  renderer.update(4);
  expect(input()).toEqual(fixed);
  renderer.update(90);
  renderer.update(-2);
  renderer.update(4);
  expect(input()).toEqual(fixed);
  expect(arrays(other.root.children[1] as ParticleMesh)).toEqual(fixed.particles);
  expect(particleMeta.seconds).toBe(ropeMeta.seconds);
  expect(sampleMapWind(wind, 10)).toBe(12);
  expect(sampleMapWind(wind, 11)).toBe(28);
  expect(sampleMapWind(null, 4)).toBe(0);
  renderer.dispose();
  other.dispose();
});

it('detaches and disposes the two draw resources and gracefully handles an empty map', () => {
  const parent = new Group();
  const ambient = new MapAmbientEffectsRenderer({ wind, ropes: [rope], emitters: [rain] });
  parent.add(ambient.root);
  const disposed = vi.fn();
  // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- ambient.root only holds the rope/particle meshes MapAmbientEffectsRenderer builds; downcast from Object3D to observe their disposal
  for (const mesh of ambient.root.children as RopeMesh[]) {
    mesh.geometry.addEventListener('dispose', disposed);
    mesh.material.addEventListener('dispose', disposed);
  }
  const particles = ambient.root.children[1] as ParticleMesh;
  (particles.material.userData['ambientParticles'] as ParticleMeta).spriteMasks.value.addEventListener('dispose', disposed);
  ambient.dispose();
  expect(parent.children).toHaveLength(0);
  expect(disposed).toHaveBeenCalledTimes(5);
  const empty = new MapAmbientEffectsRenderer({ wind: null, ropes: [], emitters: [{ ...rain, start_active: false }] });
  empty.update(NaN);
  expect(empty.root.visible).toBe(false);
  empty.update(1.0);
  expect(empty.root.visible).toBe(true);
  expect(empty.root.children).toHaveLength(0);
  empty.dispose();
});
