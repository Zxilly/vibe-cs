import {
  Bone, BoxGeometry, DepthFormat, Group, Mesh, MeshDepthMaterial, PerspectiveCamera, type Camera,
  Skeleton, SkinnedMesh, UnsignedIntType, Vector3, WebGLRenderTarget, type Scene, type WebGLRenderer,
} from 'three';
import { expect, it, vi } from 'vitest';

import { PLAYER_SUN_SHADOW_SIZE, PlayerSunShadowPass } from './playerSunShadows';

function gpu() {
  const before = new WebGLRenderTarget(2, 2);
  let bound: WebGLRenderTarget | null = before;
  let rendered: Mesh[] = [];
  const setRenderTarget = vi.fn((target: WebGLRenderTarget | null) => { bound = target; });
  const clear = vi.fn();
  const render = vi.fn((scene: Scene, _camera: Camera) => {
    rendered = [];
    scene.traverseVisible((child) => { if (child instanceof Mesh) rendered.push(child); });
  });
  const renderer = {
    autoClear: true, xr: { enabled: true }, getRenderTarget: () => bound,
    getActiveCubeFace: () => 2, getActiveMipmapLevel: () => 1, setRenderTarget, clear, render,
  } as unknown as WebGLRenderer;
  return { renderer, before, setRenderTarget, clear, render, drawn: () => rendered };
}

const sun = new Vector3(1, 2.5, -0.7);
function view() {
  const camera = new PerspectiveCamera(60, 16 / 9, 2, 50_000);
  camera.position.set(0, 100, 200);
  camera.lookAt(0, 32, -120);
  return camera;
}

function actor(x = 0, z = -100) {
  const root = new Group();
  root.position.set(x, 0, z);
  const torso = new SkinnedMesh(new BoxGeometry(10, 40, 8));
  const bone = new Bone();
  torso.add(bone);
  root.add(torso);
  torso.bind(new Skeleton([bone]));
  const weapon = new Mesh(new BoxGeometry(8, 4, 17));
  weapon.position.set(0, 56, -12);
  root.add(weapon);
  return { root, torso, bone, weapon, radius: 28, height: 75, meshes: [{ mesh: torso }, { mesh: weapon }], active: true };
}

it('renders the posed POV body and visible held weapon into one reusable depth atlas', () => {
  const pass = new PlayerSunShadowPass();
  const gl = gpu();
  const camera = view();
  const local = actor();
  const cutoutDepth = new MeshDepthMaterial({ alphaTest: 0.5, colorWrite: false });
  local.root.visible = false;
  local.bone.position.y = 14;
  local.torso.position.y = 3;
  const other = actor(70);
  other.weapon.visible = false;
  pass.setCasters([{ ...local, meshes: [local.meshes[0]!, { mesh: local.weapon, depthMaterial: cutoutDepth }] }, other]);
  expect(pass.render(gl.renderer, camera, sun, local.root)).toBe(true);
  const atlas = gl.setRenderTarget.mock.calls[0]![0]!;
  expect([atlas.width, atlas.height]).toEqual([PLAYER_SUN_SHADOW_SIZE, PLAYER_SUN_SHADOW_SIZE]);
  expect(atlas.depthTexture).toBe(pass.depthTexture);
  expect(pass.depthTexture).toMatchObject({ format: DepthFormat, type: UnsignedIntType });
  expect(gl.clear).toHaveBeenCalledExactlyOnceWith(false, true, false);
  const [torso, weapon, outside] = gl.drawn();
  expect(torso).toBeInstanceOf(SkinnedMesh);
  expect((torso as SkinnedMesh).skeleton).toBe(local.torso.skeleton);
  expect((torso as SkinnedMesh).bindMatrixInverse).toEqual(local.torso.matrixWorld.clone().invert());
  expect(new Vector3().setFromMatrixPosition(local.bone.matrixWorld).y).toBe(17);
  expect(weapon?.geometry).toBe(local.weapon.geometry);
  expect(weapon?.material).toBe(cutoutDepth);
  expect(outside?.geometry).toBe(other.torso.geometry);
  expect(gl.drawn()).toHaveLength(3);
  expect(local.root.visible).toBe(false);
  expect(other.weapon.visible).toBe(false);
  expect(gl.renderer.getRenderTarget()).toBe(gl.before);
  expect(gl.setRenderTarget).toHaveBeenLastCalledWith(gl.before, 2, 1);
  expect(gl.renderer.xr.enabled).toBe(true);
  expect(gl.renderer.autoClear).toBe(true);
  expect(pass.render(gl.renderer, camera, sun, local.root)).toBe(true);
  expect(gl.setRenderTarget.mock.calls[2]![0]).toBe(atlas);
  const disposed = vi.fn();
  atlas.addEventListener('dispose', disposed);
  pass.dispose();
  expect(disposed).toHaveBeenCalledOnce();
  cutoutDepth.dispose();
});

it('fits stable texels around casters and discards unrelated offscreen or inactive geometry', () => {
  const pass = new PlayerSunShadowPass();
  const gl = gpu();
  const camera = view();
  const selected = actor();
  pass.setCasters([selected, actor(30_000), { ...actor(150), active: false }]);
  expect(pass.render(gl.renderer, camera, sun)).toBe(true);
  expect(gl.drawn()).toHaveLength(2);
  const { playerSunShadowMatrix: { value: matrix }, playerSunShadowBiasScale: { value: bias } } = pass.uniforms;
  const first = new Vector3(0, 0, -100).applyMatrix4(matrix);
  expect(first.x).toBeGreaterThan(0.1);
  expect(first.x).toBeLessThan(0.9);
  expect(first.z).toBeGreaterThan(0);
  expect(first.z).toBeLessThan(1);
  camera.position.x += bias.x * 0.1;
  expect(pass.render(gl.renderer, camera, sun)).toBe(true);
  const moved = new Vector3(0, 0, -100).applyMatrix4(matrix);
  expect(moved.x).toBe(first.x);
  expect(moved.y).toBe(first.y);
  expect(pass.render(gl.renderer, camera, new Vector3())).toBe(false);
  expect(pass.uniforms.playerSunShadowEnabled.value).toBe(false);
  selected.root.visible = false;
  expect(pass.render(gl.renderer, camera, sun)).toBe(false);
  expect(gl.render).toHaveBeenCalledTimes(2);
  pass.dispose();
});

it('restores the original render target and keeps receiver sampling disabled on draw failure', () => {
  const pass = new PlayerSunShadowPass();
  const gl = gpu();
  pass.setCasters([actor()]);
  gl.render.mockImplementationOnce(() => { throw new Error('framebuffer lost'); });
  expect(() => pass.render(gl.renderer, view(), sun)).toThrow('framebuffer lost');
  expect(gl.renderer.getRenderTarget()).toBe(gl.before);
  expect(gl.renderer.autoClear).toBe(true);
  expect(gl.renderer.xr.enabled).toBe(true);
  expect(pass.uniforms.playerSunShadowEnabled.value).toBe(false);
  pass.dispose();
});

it('casts from the map around the camera without requiring a visible player', () => {
  const pass = new PlayerSunShadowPass();
  const gl = gpu();
  const root = new Group();
  const prop = new Mesh(new BoxGeometry(8, 12, 10));
  root.add(prop);
  const setView = vi.fn();
  pass.setWorld({ root, setView });
  expect(pass.render(gl.renderer, view(), sun)).toBe(true);
  expect(gl.drawn()).toEqual([prop]);
  expect(setView).toHaveBeenCalledWith(gl.render.mock.calls[0]?.[1]);
  pass.setWorld(null);
  expect(root.parent).toBeNull();
  expect(pass.render(gl.renderer, view(), sun)).toBe(false);
  pass.dispose();
});
