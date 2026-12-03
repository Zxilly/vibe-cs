import {
  Bone, BoxGeometry, DepthFormat, Group, LessEqualCompare, LinearFilter, Mesh, MeshBasicMaterial, MeshDepthMaterial, PerspectiveCamera, Plane, type Camera,
  Skeleton, SkinnedMesh, UnsignedIntType, Vector3, WebGLRenderTarget, type Material, type Scene, type WebGLRenderer,
} from 'three';
import { expect, it, vi } from 'vitest';

import { PLAYER_SUN_SHADOW_FAR_SIZE, PLAYER_SUN_SHADOW_SIZE, PlayerSunShadowPass } from './playerSunShadows';
import { mapVisibility } from './mapSceneVisibility';

function gpu() {
  const before = new WebGLRenderTarget(2, 2);
  let bound: WebGLRenderTarget | null = before;
  let rendered: Mesh[] = [];
  const draws: Mesh[][] = [];
  const setRenderTarget = vi.fn((target: WebGLRenderTarget | null) => { bound = target; });
  const clear = vi.fn();
  const initRenderTarget = vi.fn<(target: WebGLRenderTarget) => void>();
  const blitFramebuffer = vi.fn();
  const getError = vi.fn(() => 0);
  const bindFramebuffer = vi.fn();
  const getParameter = vi.fn(() => bound);
  const context = { getError, getParameter, blitFramebuffer, NO_ERROR: 0, READ_FRAMEBUFFER: 1,
    DRAW_FRAMEBUFFER_BINDING: 2, DEPTH_BUFFER_BIT: 0x100, NEAREST: 0x2600 };
  const render = vi.fn((scene: Scene, _camera: Camera) => {
    rendered = [];
    scene.traverseVisible((child) => { if (child instanceof Mesh) rendered.push(child); });
    draws.push(rendered);
  });
  const renderer = {
    autoClear: true, xr: { enabled: true }, getRenderTarget: () => bound,
    getActiveCubeFace: () => 2, getActiveMipmapLevel: () => 1, setRenderTarget, initRenderTarget, clear, render,
    getContext: () => context, state: { bindFramebuffer },
  } as unknown as WebGLRenderer;
  return { renderer, before, setRenderTarget, initRenderTarget, clear, render, blitFramebuffer, getError, bindFramebuffer, draws, drawn: () => rendered };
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

it('initializes the comparison atlas for both cascades before the first sunless frame', () => {
  const pass = new PlayerSunShadowPass();
  const gl = gpu();
  const camera = view();

  expect(pass.render(gl.renderer, camera, new Vector3())).toBe(false);
  expect(gl.initRenderTarget).toHaveBeenCalledOnce();
  const atlas = gl.initRenderTarget.mock.calls[0]![0];
  expect([atlas.width, atlas.height]).toEqual([PLAYER_SUN_SHADOW_FAR_SIZE + PLAYER_SUN_SHADOW_SIZE, PLAYER_SUN_SHADOW_SIZE]);
  expect(atlas.depthTexture).toBe(pass.uniforms.playerSunShadowDepth.value);
  expect(atlas.depthTexture).toMatchObject({ compareFunction: LessEqualCompare, minFilter: LinearFilter, magFilter: LinearFilter });
  expect(pass.uniforms.playerSunShadowEnabled.value).toBe(false);
  expect(gl.render).not.toHaveBeenCalled();
  expect(pass.render(gl.renderer, camera, new Vector3())).toBe(false);
  expect(gl.initRenderTarget).toHaveBeenCalledOnce();
  pass.dispose();
});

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
  expect([atlas.width, atlas.height]).toEqual([PLAYER_SUN_SHADOW_FAR_SIZE + PLAYER_SUN_SHADOW_SIZE, PLAYER_SUN_SHADOW_SIZE]);
  expect(atlas.scissor.toArray()).toEqual([0, 0, PLAYER_SUN_SHADOW_FAR_SIZE, PLAYER_SUN_SHADOW_FAR_SIZE]);
  expect(atlas.scissorTest).toBe(true);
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

function world() {
  const root = new Group();
  const cut = new Plane(new Vector3(0, -1, 0), 1e7);
  const material = new MeshBasicMaterial({ colorWrite: false, clippingPlanes: [cut] });
  const prop = new Mesh(new BoxGeometry(8, 12, 10), material);
  const offscreen = new Mesh(prop.geometry, material);
  offscreen.position.x = 30_000;
  root.add(prop, offscreen);
  root.updateMatrixWorld(true);
  prop.geometry.computeBoundingBox();
  const setView = vi.fn(mapVisibility([{ mesh: prop, sections: [] }, { mesh: offscreen, sections: [] }], [cut]));
  return { root, dynamicRoot: new Group(), setView, prop, cut };
}

it('composites moved and broken props without invalidating the static shadow cache', () => {
  const pass = new PlayerSunShadowPass();
  const gl = gpu();
  const camera = view();
  const map = world();
  const placement = new Group();
  const door = map.prop.clone();
  placement.add(door);
  map.dynamicRoot.add(placement);
  pass.setWorld(map);
  pass.render(gl.renderer, camera, sun);
  expect(gl.draws).toEqual([[map.prop], [door], [map.prop], [door]]);
  placement.rotation.y = Math.PI / 2;
  pass.render(gl.renderer, camera, sun);
  expect(gl.draws.slice(4)).toEqual([[door], [door]]);
  placement.visible = false;
  pass.render(gl.renderer, camera, sun);
  expect(gl.draws).toHaveLength(6);
  expect(gl.blitFramebuffer).toHaveBeenCalledTimes(6);
  expect(map.setView).toHaveBeenCalledTimes(2);
  pass.setWorld(null);
  expect(map.dynamicRoot.parent).toBeNull();
  pass.dispose();
});

it('casts from the map without actors and reuses the composed depth until it changes', () => {
  const pass = new PlayerSunShadowPass();
  const gl = gpu();
  const map = world();
  pass.setWorld(map);
  expect(pass.render(gl.renderer, view(), sun)).toBe(true);
  expect(gl.draws).toEqual([[map.prop], [map.prop]]);
  expect(map.setView.mock.calls).toEqual(gl.render.mock.calls.map(([, camera]) => [camera]));
  expect(gl.blitFramebuffer).toHaveBeenCalledTimes(2);
  expect(gl.blitFramebuffer).toHaveBeenNthCalledWith(1, 0, 0, 1024, 1024, 0, 0, 1024, 1024, 0x100, 0x2600);
  expect(gl.blitFramebuffer).toHaveBeenNthCalledWith(2, 0, 0, 2048, 2048, 1024, 0, 3072, 2048, 0x100, 0x2600);
  expect(pass.render(gl.renderer, view(), sun)).toBe(true);
  expect(gl.render).toHaveBeenCalledTimes(2);
  expect(gl.blitFramebuffer).toHaveBeenCalledTimes(2);
  pass.setWorld(null);
  expect(map.root.parent).toBeNull();
  expect(pass.render(gl.renderer, view(), sun)).toBe(false);
  pass.dispose();
});

it('fits the static cache around camera motion and updates skinned poses without redrawing the map', () => {
  const pass = new PlayerSunShadowPass();
  const gl = gpu();
  const camera = view();
  const map = world();
  const local = actor();
  pass.setWorld(map);
  pass.setCasters([local]);
  expect(pass.render(gl.renderer, camera, sun)).toBe(true);
  expect(gl.draws).toHaveLength(3);
  expect(gl.draws[0]).toEqual([map.prop]);
  expect(gl.draws[1]?.map((mesh) => mesh.geometry)).toEqual([local.torso.geometry, local.weapon.geometry]);
  expect(gl.draws[2]).toEqual([map.prop]);
  const { playerSunShadowMatrix, playerSunShadowNearMatrix, playerSunShadowNearBiasScale, playerSunShadowBiasScale,
    playerSunShadowViewDepth, playerSunShadowCrossfade } = pass.uniforms;
  expect(playerSunShadowNearBiasScale.value.x).toBeCloseTo(0.19, 2);
  expect(playerSunShadowBiasScale.value.x / playerSunShadowNearBiasScale.value.x).toBeGreaterThan(4);
  const [start, end] = playerSunShadowCrossfade.value.toArray();
  expect(start).toBeLessThan(end);
  const ray = camera.getWorldDirection(new Vector3());
  const point = camera.position.clone().addScaledVector(ray, (start + end) * 0.5);
  const depth = playerSunShadowViewDepth.value;
  expect(point.x * depth.x + point.y * depth.y + point.z * depth.z + depth.w).toBeCloseTo((start + end) * 0.5);
  for (const { value: matrix } of [playerSunShadowMatrix, playerSunShadowNearMatrix]) {
    const uv = point.clone().applyMatrix4(matrix).toArray();
    expect(uv.every((coordinate) => coordinate > 0 && coordinate < 1)).toBe(true);
  }
  const matrix = playerSunShadowMatrix.value.clone();
  const near = playerSunShadowNearMatrix.value.clone();

  local.root.position.x = 60;
  local.bone.position.y = 12;
  camera.position.x += playerSunShadowNearBiasScale.value.x * 0.1;
  expect(pass.render(gl.renderer, camera, sun)).toBe(true);
  expect(new Vector3().setFromMatrixPosition(local.bone.matrixWorld).toArray()).toEqual([60, 12, -100]);
  expect(playerSunShadowNearMatrix.value).toEqual(near);
  camera.position.x += 90;
  camera.rotateY(0.1);
  expect(pass.render(gl.renderer, camera, sun)).toBe(true);
  expect(map.setView).toHaveBeenCalledTimes(3);
  expect(playerSunShadowNearMatrix.value).not.toEqual(near);
  expect(gl.getError).toHaveBeenCalledOnce();
  expect(playerSunShadowMatrix.value).toEqual(matrix);

  local.active = false;
  expect(pass.render(gl.renderer, camera, sun)).toBe(true);
  expect(map.setView).toHaveBeenCalledTimes(3);
  pass.dispose();
});

it('composites a near actor into both cascades and keeps distant actors in the world cascade', () => {
  const pass = new PlayerSunShadowPass();
  const gl = gpu();
  const camera = view();
  camera.position.set(0, 64, 0);
  camera.lookAt(0, 64, -1);
  const near = actor(0, -40);
  near.root.visible = false;
  const far = actor(0, -450);
  const map = world();
  pass.setWorld(map);
  pass.setCasters([near, far]);
  expect(pass.render(gl.renderer, camera, new Vector3(0, 1, 0), near.root)).toBe(true);
  expect(gl.draws[1]?.map((mesh) => mesh.geometry)).toEqual([
    near.torso.geometry, near.weapon.geometry, far.torso.geometry, far.weapon.geometry,
  ]);
  expect(gl.draws[3]?.map((mesh) => mesh.geometry)).toEqual([near.torso.geometry, near.weapon.geometry]);
  pass.dispose();
});

it('invalidates static depth on camera exit, cutaway, sun direction and map replacement', () => {
  const pass = new PlayerSunShadowPass();
  const gl = gpu();
  const camera = view();
  const map = world();
  pass.setWorld(map);
  expect(pass.render(gl.renderer, camera, sun)).toBe(true);
  const matrix = pass.uniforms.playerSunShadowMatrix.value.clone();
  camera.position.x += 1000;
  expect(pass.render(gl.renderer, camera, sun)).toBe(true);
  expect(map.setView).toHaveBeenCalledTimes(4);
  expect(pass.uniforms.playerSunShadowMatrix.value).not.toEqual(matrix);
  map.cut.constant = 10;
  expect(pass.render(gl.renderer, camera, sun)).toBe(true);
  expect(map.setView).toHaveBeenCalledTimes(6);
  expect(pass.render(gl.renderer, camera, new Vector3(-1, 2.5, -0.7))).toBe(true);
  expect(map.setView).toHaveBeenCalledTimes(8);
  const replacement = world();
  pass.setWorld(replacement);
  expect(map.root.parent).toBeNull();
  expect(pass.render(gl.renderer, camera, sun)).toBe(true);
  expect(replacement.setView).toHaveBeenCalledTimes(2);
  expect(gl.clear).toHaveBeenCalledTimes(10);
  pass.dispose();
});

it('uses the fullscreen copy for both cascades after a rejected depth blit and disposes the targets', () => {
  const pass = new PlayerSunShadowPass();
  const gl = gpu();
  const map = world();
  pass.setWorld(map);
  pass.setCasters([actor()]);
  gl.getError.mockReturnValueOnce(1282);
  const camera = view();
  expect(pass.render(gl.renderer, camera, sun)).toBe(true);
  expect(pass.render(gl.renderer, camera, sun)).toBe(true);
  expect(gl.draws.map((meshes) => meshes.length)).toEqual([1, 1, 2, 1, 1, 1, 2]);
  expect(gl.blitFramebuffer).toHaveBeenCalledOnce();
  expect(gl.bindFramebuffer).toHaveBeenLastCalledWith(1, null);
  expect(gl.draws[1]?.[0]?.material).toMatchObject({ depthWrite: true, colorWrite: false });
  expect(gl.renderer.getRenderTarget()).toBe(gl.before);
  const targets = new Set(gl.setRenderTarget.mock.calls.map(([target]) => target));
  targets.delete(gl.before);
  expect(targets.size).toBe(3);
  const disposed = vi.fn();
  for (const target of targets) {
    target!.addEventListener('dispose', disposed);
  }
  const [staticWorld, combined, staticNear] = targets;
  expect([staticWorld!.width, staticWorld!.height]).toEqual([1024, 1024]);
  expect([staticNear!.width, staticNear!.height]).toEqual([2048, 2048]);
  expect(staticWorld!.depthTexture!.compareFunction).toBeNull();
  expect(staticNear!.depthTexture!.compareFunction).toBeNull();
  expect(combined!.depthTexture).toBe(pass.depthTexture);
  const disposedCopy = vi.fn();
  for (const quad of [gl.draws[1]![0]!, gl.draws[4]![0]!]) {
    quad.geometry.addEventListener('dispose', disposedCopy);
    (quad.material as Material).addEventListener('dispose', disposedCopy);
  }
  pass.dispose();
  expect(disposed).toHaveBeenCalledTimes(3);
  expect(disposedCopy).toHaveBeenCalledTimes(4);
  expect(map.root.parent).toBeNull();
});
