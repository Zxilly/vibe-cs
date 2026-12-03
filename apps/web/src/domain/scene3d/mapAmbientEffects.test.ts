import { Camera, Color, Group, InstancedMesh, Mesh, Scene, Vector4, type BufferGeometry, type RawShaderMaterial, type WebGLRenderer } from 'three';
import { expect, it, vi } from 'vitest';

import {
  MapAmbientEffectsRenderer, ropeCatenary, sampleMapWind,
  type MapAmbientBundle, type MapParticleEmitter, type MapRopeSegment, type MapWind,
} from './mapAmbientEffects';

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

type RopeMesh = Mesh<BufferGeometry, RawShaderMaterial>;
type ParticleMesh = InstancedMesh<BufferGeometry, RawShaderMaterial>;
const arrays = (mesh: Mesh<BufferGeometry>) =>
  Object.fromEntries(Object.entries(mesh.geometry.attributes).map(([key, attribute]) => [key, Array.from(attribute.array)]));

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

it('batches spans with Source-space endpoints, radius scales and bounded indices', () => {
  const renderer = new MapAmbientEffectsRenderer({ emitters: [], wind, ropes: [
    rope, { ...rope, start: [20, 2, 8], end: [20, 2, 80], subdivisions: 1 },
    { ...rope, end: rope.start },
  ] });
  const [mesh] = renderer.root.children as RopeMesh[];
  expect(renderer.root.children).toHaveLength(1);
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
  expect(mesh!.material.uniforms['windDirection']!.value.toArray()).toEqual([0, 0, -1]);
  renderer.dispose();
});

it('calibrates Mirage wires separately from authored heavy cables and uses the current physical viewport', () => {
  const renderer = new MapAmbientEffectsRenderer({ emitters: [], wind: null, ropes: [{
    ...rope, width: 1, radius_scales: [[1, 1], [4, 0.1]], color: [1, 1, 1], node_colors: [[1, 1, 1], [1, 1, 1]],
    material: 'materials/cable/csgo_placeholder_cable.vmat',
  }] });
  const [mesh] = renderer.root.children as [RopeMesh];
  const data = mesh.geometry.getAttribute('cable');
  expect(data.getX(0)).toBeCloseTo(0.425);
  expect(data.getX(24)).toBeCloseTo(0.65);
  expect(data.getY(24)).toBeCloseTo(0.35);
  expect(data.getX(1)).toBe(-data.getX(0));
  const tint = mesh.geometry.getAttribute('cableColor');
  const [r, g, b] = new Color('#2a2c30').toArray();
  expect(tint.getX(0)).toBeCloseTo(r!, 6);
  expect(tint.getY(0)).toBeCloseTo(g!, 6);
  expect(tint.getZ(0)).toBeCloseTo(b!, 6);
  expect(tint.getW(0)).toBe(1);
  expect(mesh.material.transparent).toBe(true);
  expect(mesh.material.depthWrite).toBe(false);
  expect(mesh.material.vertexShader).toContain('min(radiusPx, 0.65)');
  expect(mesh.material.fragmentShader).toContain('coverage * opacity');
  const viewport = new Vector4(6, 8, 1728, 972);
  const webgl = { getCurrentViewport: (out: Vector4) => out.copy(viewport) } as WebGLRenderer;
  const scene = new Scene(), camera = new Camera();
  const group = new Group();
  mesh.onBeforeRender(webgl, scene, camera, mesh.geometry, mesh.material, group);
  expect(mesh.material.uniforms['viewportSize']!.value.toArray()).toEqual([1728, 972]);
  viewport.set(0, 0, 640, 360);
  mesh.onBeforeRender(webgl, scene, camera, mesh.geometry, mesh.material, group);
  expect(mesh.material.uniforms['viewportSize']!.value.toArray()).toEqual([640, 360]);
  renderer.dispose();
});

it('pools active weather, foam, steam and dust into one instanced mesh', () => {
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
  expect(particles.count).toBe(222);
  expect(particles.material.depthWrite).toBe(false);
  expect(particles.material.forceSinglePass).toBe(true);
  const { sourceMode, rainHalfSize, speedLife } = arrays(particles);
  expect(sourceMode!.slice(0, 4)).toEqual([25, 100, -50, 0]);
  expect(rainHalfSize!.slice(0, 3)).toEqual([20, 40, 30]);
  expect(speedLife![1]).toBeLessThan(-200);
  expect(new Set(sourceMode!.filter((_, index) => index % 4 === 3))).toEqual(new Set([0, 2, 3, 4, 5, 6, 7]));
  renderer.dispose();
});

it('restores identical GPU inputs on pause, reverse and seek', () => {
  const bundle: MapAmbientBundle = { wind, ropes: [rope], emitters: [rain] };
  const renderer = new MapAmbientEffectsRenderer(bundle);
  const other = new MapAmbientEffectsRenderer(bundle);
  const [mesh, particles] = renderer.root.children as [RopeMesh, ParticleMesh];
  const input = () => ({
    time: mesh.material.uniforms['seconds']!.value,
    speed: mesh.material.uniforms['windSpeed']!.value,
    curve: arrays(mesh), particles: arrays(particles),
  });
  renderer.update(4);
  const fixed = input();
  expect(fixed.speed).toBe(28);
  renderer.update(4);
  expect(input()).toEqual(fixed);
  renderer.update(90);
  renderer.update(-2);
  renderer.update(4);
  expect(input()).toEqual(fixed);
  expect(arrays(other.root.children[1] as ParticleMesh)).toEqual(fixed.particles);
  expect(particles.material.uniforms['seconds']).toBe(mesh.material.uniforms['seconds']);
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
  for (const mesh of ambient.root.children as RopeMesh[]) {
    mesh.geometry.addEventListener('dispose', disposed);
    mesh.material.addEventListener('dispose', disposed);
  }
  ambient.dispose();
  expect(parent.children).toHaveLength(0);
  expect(disposed).toHaveBeenCalledTimes(4);
  const empty = new MapAmbientEffectsRenderer({ wind: null, ropes: [], emitters: [{ ...rain, start_active: false }] });
  empty.update(NaN);
  expect(empty.root.visible).toBe(false);
  empty.update(1.0);
  expect(empty.root.visible).toBe(true);
  expect(empty.root.children).toHaveLength(0);
  empty.dispose();
});
