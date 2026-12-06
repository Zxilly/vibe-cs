import { readFileSync } from 'node:fs';
import { join } from 'node:path';

import { LinearFilter, Matrix4, Mesh, OrthographicCamera, PerspectiveCamera, SkinnedMesh, Vector3, Vector4 } from 'three';
import { RenderTarget, WGSLNodeBuilder, WebGPURenderer } from 'three/webgpu';
import { describe, expect, it, vi } from 'vitest';

import { readPlayerKit, readSkinnedModel, type NativeActionClip, type PlayerPose, type SkinnedModel } from '../../data/playerAssetBinary';
import { mockAgentModel, mockPlayerKit, mockWeaponModel } from '../../dev/mockPlayerAssets';
import type { ReplayFrameRecord, ReplayPlayerRecord } from '../../shared/desktop/dto';
import { replayMotion } from '../../test/fixtures/matchAnalysis';
import { frameIndexAtTick } from '../map/replayModel';
import { playerAgentKey, playerWeaponKey, viewmodelAssetNeeds } from './playerLooks';
import { playerLightingUniforms, type PlayerNodeMaterial } from './playerMaterials';
import { createPoseRig, playerMotion, viewmodelMotionAt, type PlayerReplayEvents, type ViewmodelAction } from './playerPose';
import { isNodeMaterial } from './tslCommon';
import { charmInertia, CLASSIC_VIEWMODEL_PROFILE, FirstPersonViewmodelRenderer, type ViewmodelFrame } from './viewmodelRenderer';

const TICK_RATE = 64;
const CAMERA = new Matrix4().makeRotationY(Math.PI / 2).setPosition(90, 70, 30);

function player(changes: Partial<ReplayPlayerRecord> = {}): ReplayPlayerRecord {
  return { id: 'p', name: 'observed', side: 'T', team: 'A', character: 5036, position: [100, 30, 5],
    yaw: 0, pitch: 0, health: 100, armor: 100, alive: true, weapon: 'ak47', weapon_item: 7, weapon_paint: null,
    duck: 0, input: null, motion: replayMotion({ active_weapon_entity: 10 }), ...changes };
}

function frame(tick: number, subject = player(), shotTick?: number): ReplayFrameRecord {
  return { tick, players: [subject], projectiles: [], bomb: null,
    weapon_fires: shotTick === undefined ? [] : [{ player_id: subject.id, tick: shotTick, silenced: false,
      weapon_item: subject.weapon_item!, weapon_entity: subject.motion?.active_weapon_entity ?? null }] };
}

function moved(bind: PlayerPose, bone: number, distance: number): PlayerPose {
  const translations = new Float32Array([...bind.translations, ...bind.translations]);
  const offset = bind.translations.length + bone * 3;
  translations[offset] = translations[offset]! + distance;
  return { frames: 2, translations, rotations: new Float32Array([...bind.rotations, ...bind.rotations]),
    scales: new Float32Array([...bind.scales, ...bind.scales]) };
}

function kitWithActions() {
  const kit = readPlayerKit(mockPlayerKit());
  const idle = kit.actionClips[0]!;
  const branches = ['draw', 'shoot', 'shoot_empty', 'reload', 'reload_empty', 'silencer_attach', 'silencer_detach',
    'pullpin', 'throwcharge_low', 'throwcharge_mid', 'throwcharge_high', 'throw_underhand', 'throw_overhand',
    'light_hit', 'light_miss', 'heavy_hit', 'heavy_miss', 'heavy_backstab', 'shoot_left', 'shoot_right'];
  const clips: NativeActionClip[] = branches.map((name) => ({
    ...idle, name, frames: 2, duration: 0.5, fps: 2, pose: moved(kit.viewmodelSkeleton.bind, 1, -4),
    secondary: [{ ...idle.secondary[0]!, frames: 2, duration: 0.25, fps: 4, pose: moved(kit.skeletons[2]!.bind, 1, -2) }],
  }));
  const actions = new Map([['idle', idle.name], ...branches.map((branch) => [branch, branch] as const)]);
  const weapon = kit.weapons.get(7)!;
  return { ...kit, actionClips: [idle, ...clips], weapons: new Map([...kit.weapons,
    ...[2, 7, 9, 42, 44, 61].map((item) => [item, { ...weapon, item, viewmodelActions: actions }] as const)]) };
}

function setup(decorate: (gun: SkinnedModel) => SkinnedModel = (gun) => gun) {
  const light = playerLightingUniforms();
  const viewmodel = new FirstPersonViewmodelRenderer(() => true, light);
  const arms = readSkinnedModel(mockAgentModel(5036, 'firstperson'), 'agent', 'firstperson');
  const gun = readSkinnedModel(mockWeaponModel(7, 'firstperson'), 'weapon', 'firstperson');
  const fixtures = kitWithActions();
  const attachments = new Map(gun.attachments);
  const muzzle = attachments.get('muzzle_flash')!;
  attachments.set('muzzle_flash', { ...muzzle, boneIndex: 1 });
  const models = { kit: fixtures, agents: new Map([[playerAgentKey(player(), 'firstperson')!, arms]]),
    weapons: new Map([[playerWeaponKey(player(), 'firstperson')!, decorate({ ...gun, attachments })]]) };
  viewmodel.setModels(models);
  return { viewmodel, light, models };
}

describe('first-person charm', () => {
  const anchor = new Vector3(10, -1.1, 0);
  const down = new Vector3(0, 0, -1);
  const tip = anchor.clone().addScaledVector(down, 2);
  function decorated(gun: SkinnedModel, animated: boolean): SkinnedModel {
    const bone = gun.skeleton.bones.length;
    const vertex = gun.vertexCount;
    const name = 'vibe_charm_swing';
    const { bind, bones, parents } = gun.skeleton;
    return {
      ...gun, rig: animated ? gun.rig : null,
      attachments: new Map([...gun.attachments, [name, {
        name, boneIndex: bone, localPosition: [0, 0, 0], localRotation: [0, 0, 0, 1],
      }]]),
      skeleton: { bones: [...bones, name], parents: [...parents, 0],
        bind: { frames: 1, translations: Float32Array.from([...bind.translations, ...anchor.toArray()]),
          rotations: Float32Array.from([...bind.rotations, 0, 0, 0, 1]),
          scales: Float32Array.from([...bind.scales, 1]) } },
      inverseBinds: Float32Array.from([...gun.inverseBinds,
        ...new Matrix4().makeTranslation(-anchor.x, -anchor.y, -anchor.z).elements]),
      vertexCount: vertex + 3,
      positions: Float32Array.from([...gun.positions, ...anchor.toArray(), ...tip.toArray(), tip.x + 0.1, tip.y, tip.z]),
      normals: Float32Array.from([...gun.normals, 0, -1, 0, 0, -1, 0, 0, -1, 0]),
      uvs: Float32Array.from([...gun.uvs, 0, 0, 0, 1, 1, 1]),
      joints: Uint8Array.from([...gun.joints, bone, 0, 0, 0, bone, 0, 0, 0, bone, 0, 0, 0]),
      weights: Uint8Array.from([...gun.weights, 255, 0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0]),
      indices: Uint16Array.from([...gun.indices, vertex, vertex + 1, vertex + 2]),
      draws: [...gun.draws, { first: gun.indices.length, count: 3, material: 0 }],
    };
  }

  it('reconstructs a continuous, damped response to turn, strafe, jump and recoil at arbitrary seek order', () => {
    const subject = player();
    const still = [frame(100), frame(104), frame(108, subject)];
    const stimuli = [
      { frames: [frame(100, player({ yaw: 170 })), frame(104, player({ yaw: 170 })), frame(108, player({ yaw: -170 }))],
        axis: 'z' },
      { frames: [frame(100), frame(104), frame(108, player({ position: [100, 42, 5] }))], axis: 'z' },
      { frames: [frame(100), frame(104), frame(108, player({ position: [100, 30, 14] }))], axis: 'y' },
      { frames: still, fires: frame(108, subject, 108).weapon_fires, axis: 'x' },
    ] as const;
    for (const stimulus of stimuli) {
      const track = { weaponFires: 'fires' in stimulus ? stimulus.fires : [] };
      const out = new Vector3();
      const sample = (tick: number) => charmInertia(stimulus.frames, track, subject, tick, TICK_RATE, out).clone();
      expect(sample(108).length()).toBe(0);
      expect(sample(108.01).length()).toBeLessThan(0.01);
      const peak = sample(112);
      expect(Math.abs(peak[stimulus.axis])).toBeGreaterThan(0.15);
      expect(peak.dot(sample(123))).toBeLessThan(0);
      expect(sample(200).length()).toBe(0);
      expect(sample(112)).toEqual(peak);
    }
    expect(charmInertia(still, { weaponFires: [] }, subject, 112, TICK_RATE, new Vector3()).length()).toBe(0);
  });

  it.each([true, false])('holds the ring in place and limits the swing against the receiver (animated=%s)', (animated) => {
    const { viewmodel } = setup((gun) => decorated(gun, animated));
    const subject = player();
    const run = (y: number) => [frame(100), frame(104), frame(108, player({ position: [100, y, 5] }))];
    const sample = (tick: number, cameraToWorld = CAMERA) => {
      expect(viewmodel.update({ player: subject, tick, cameraToWorld })).toBe(true);
      // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- getObjectsByProperty(isMesh, true) returns only Mesh instances behind an Object3D[] signature
      const mesh = (viewmodel.scene.getObjectsByProperty('isMesh', true) as Mesh[]).at(-1)!;
      const first = mesh.geometry.getAttribute('position').count - 3;
      expect(mesh instanceof SkinnedMesh).toBe(animated);
      expect(mesh.getVertexPosition(first, new Vector3()).distanceTo(anchor)).toBeLessThan(1e-5);
      return mesh.getVertexPosition(first + 1, new Vector3());
    };

    viewmodel.setReplay(run(30), TICK_RATE);
    expect(sample(108).distanceTo(tip)).toBeLessThan(1e-5);
    const pitchedCamera = CAMERA.clone().multiply(new Matrix4().makeRotationX(0.2));
    const pitched = sample(108, pitchedCamera).sub(anchor).normalize();
    expect(pitched.angleTo(down)).toBeCloseTo(0.2, 4);

    viewmodel.setReplay(run(8), TICK_RATE);
    const outward = sample(112);
    expect(outward.y).toBeLessThan(-1.9);
    expect(outward.clone().sub(anchor).angleTo(down) * 180 / Math.PI).toBeCloseTo(28, 3);
    sample(140);
    sample(100);
    expect(sample(112)).toEqual(outward);

    viewmodel.setReplay(run(52), TICK_RATE);
    const inward = sample(112);
    expect(inward.y).toBeGreaterThan(-1.08);
    expect(inward.y).toBeLessThanOrEqual(-0.995);
    viewmodel.dispose();
  });
});

function apertureRenderer() {
  const viewport = new Vector4(10, 20, 400, 200);
  const scissor = new Vector4(10, 20, 400, 200);
  const target = {};
  const renderer = {
    autoClear: true, getRenderTarget: () => target, getActiveCubeFace: () => 0, getActiveMipmapLevel: () => 0,
    getPixelRatio: () => 2, getScissorTest: () => false, getViewport: (out: Vector4) => out.copy(viewport),
    getScissor: (out: Vector4) => out.copy(scissor), setScissorTest: vi.fn(), setRenderTarget: vi.fn(),
    setViewport: vi.fn(), setScissor: vi.fn(), clearDepth: vi.fn(), clear: vi.fn(), render: vi.fn(),
  };
  return { renderer, target, viewport, scissor };
}

function weaponCentroid(viewmodel: FirstPersonViewmodelRenderer, positions: Float32Array): Vector3 {
  const weapon = viewmodel.scene.getObjectsByProperty('isMesh', true)
    .find((object): object is Mesh => object instanceof Mesh && object.geometry.getAttribute('position')?.array === positions)!;
  const count = weapon.geometry.getAttribute('position').count;
  const center = new Vector3();
  const vertex = new Vector3();
  for (let i = 0; i < count; i++) center.add(weapon.getVertexPosition(i, vertex));
  return center.multiplyScalar(1 / count).applyMatrix4(weapon.matrixWorld).project(viewmodel.camera);
}

function expectWeaponPlacement(right: Vector3, left: Vector3): void {
  expect(right.x).toBeGreaterThan(0);
  expect(right.y).toBeLessThan(0);
  expect(left.x).toBeLessThan(0);
  expect(left.x).toBeCloseTo(-right.x);
  expect(left.y).toBeCloseTo(right.y);
}

describe('first-person viewmodel pass', () => {
  it('converts the 4:3 horizontal FOV and draws inside the framebuffer aperture with depth-only clearing', () => {
    const { viewmodel } = setup();
    viewmodel.setReplay([frame(100)], TICK_RATE);
    viewmodel.update({ player: player(), tick: 100, cameraToWorld: CAMERA });
    const { renderer } = apertureRenderer();
    renderer.autoClear = false;
    viewmodel.render(renderer as unknown as WebGPURenderer, 1600, 900);
    expect(viewmodel.camera.aspect).toBe(16 / 9);
    expect(Math.tan(viewmodel.camera.fov * Math.PI / 360) * (4 / 3)).toBeCloseTo(Math.tan(68 * Math.PI / 360), 10);
    expect([viewmodel.camera.near, viewmodel.camera.far]).toEqual([0.5, 128]);
    expect(renderer.setViewport).not.toHaveBeenCalled();
    expect(renderer.setScissor).not.toHaveBeenCalled();
    expect(renderer.setScissorTest).not.toHaveBeenCalled();
    expect(renderer.setRenderTarget).not.toHaveBeenCalled();
    expect(renderer.clearDepth).toHaveBeenCalledExactlyOnceWith();
    expect(renderer.clearDepth.mock.invocationCallOrder[0]).toBeLessThan(renderer.render.mock.invocationCallOrder[0]!);
    expect(renderer.render).toHaveBeenCalledExactlyOnceWith(viewmodel.scene, viewmodel.camera);
    expect(renderer.clear).not.toHaveBeenCalled();
    viewmodel.dispose();
  });

  it('fits a 2048px bilinear sun depth pass to both posed meshes and restores the color target', () => {
    const { viewmodel, light } = setup();
    light.sunDirection.value.set(1, 2, 3).normalize();
    light.sunColor.value.setScalar(1);
    viewmodel.setReplay([frame(100)], TICK_RATE);
    viewmodel.update({ player: player(), tick: 100, cameraToWorld: CAMERA, leftHanded: true });
    const { renderer, target } = apertureRenderer();
    viewmodel.render(renderer as unknown as WebGPURenderer, 1728, 972);
    expect(renderer.render).toHaveBeenCalledTimes(2);
    const [shadowScene, camera] = renderer.render.mock.calls[0]!;
    expect(camera).toBeInstanceOf(OrthographicCamera);
    expect(shadowScene.children).toHaveLength(2);
    const [shadowTarget] = renderer.setRenderTarget.mock.calls[0]!;
    expect(shadowTarget).toBeInstanceOf(RenderTarget);
    expect([shadowTarget.width, shadowTarget.height]).toEqual([2048, 2048]);
    expect(shadowTarget.depthTexture?.minFilter).toBe(LinearFilter);
    expect(shadowTarget.depthTexture?.magFilter).toBe(LinearFilter);
    expect(renderer.setRenderTarget).toHaveBeenLastCalledWith(target, 0, 0);
    expect(renderer.render).toHaveBeenLastCalledWith(viewmodel.scene, viewmodel.camera);
    expect(renderer.autoClear).toBe(true);
    expect(viewmodel.lighting.hasViewmodelSunShadow.value).toBe(true);
    expect(viewmodel.lighting.viewmodelSunBias.value).toBeGreaterThan(0);
    const sunInEyeSpace = light.sunDirection.value.clone().transformDirection(CAMERA.clone().invert());
    expect(new Vector3(0, 0, 1).applyQuaternion(camera.quaternion).dot(sunInEyeSpace)).toBeCloseTo(1);
    // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- getObjectsByProperty(isMesh, true) returns only Mesh instances behind an Object3D[] signature
    for (const mesh of viewmodel.scene.getObjectsByProperty('isMesh', true) as Mesh[]) {
      const count = mesh.geometry.getAttribute('position').count;
      for (let i = 0; i < count; i++) {
        const point = mesh.getVertexPosition(i, new Vector3()).applyMatrix4(mesh.matrixWorld)
          .applyMatrix4(viewmodel.lighting.viewmodelSunMatrix.value);
        expect(Math.max(Math.abs(point.x), Math.abs(point.y), Math.abs(point.z))).toBeLessThanOrEqual(1);
      }
    }
    viewmodel.dispose();
    expect(viewmodel.lighting.viewmodelSunShadow.value).toBeNull();
  });

  // oxlint-disable-next-line vitest/expect-expect -- assertions live in the expectWeaponPlacement helper
  it('projects the right-handed weapon to the lower right and mirrors the recorded left-handed pose', () => {
    const { viewmodel, models } = setup();
    const subject = player({ motion: replayMotion({ active_weapon_entity: 10, left_handed: true }) });
    const gun = models.weapons.get(playerWeaponKey(subject, 'firstperson')!)!;
    viewmodel.setReplay([frame(100, subject)], TICK_RATE);
    viewmodel.update({ player: subject, tick: 100, cameraToWorld: CAMERA, leftHanded: false });
    const { renderer } = apertureRenderer();
    viewmodel.render(renderer as unknown as WebGPURenderer, 1728, 972);
    const right = weaponCentroid(viewmodel, gun.positions);
    viewmodel.update({ player: subject, tick: 100, cameraToWorld: CAMERA });
    expectWeaponPlacement(right, weaponCentroid(viewmodel, gun.positions));
    viewmodel.dispose();
  });

  it('keeps attachments and lighting in the correct spaces after handedness and local sway', () => {
    const { viewmodel, light } = setup();
    viewmodel.setReplay([frame(100)], TICK_RATE);
    viewmodel.update({ player: player(), tick: 100, cameraToWorld: CAMERA });
    const right = viewmodel.getMuzzleAttachment()!.clone();
    expect(new Vector3().setFromMatrixPosition(right).toArray()).toEqual([6.5, -7.5, -38]);
    expect(viewmodel.getShellEjectAttachment()!.elements[14]).toBe(-17);
    expect(viewmodel.lighting.viewmodelWorldAnchor.value.toArray()).toEqual([100, 5, -30]);
    const meshes: SkinnedMesh[] = [];
    viewmodel.scene.traverse((object) => { if (object instanceof SkinnedMesh) meshes.push(object); });
    expect(meshes).toHaveLength(2);
    const material = (meshes[0]!.material as PlayerNodeMaterial[])[0]!;
    expect(isNodeMaterial(material)).toBe(true);
    expect(material.playerFeatures.viewmodel).toBe(true);
    expect(material.playerLighting).toBe(light);
    expect(material.playerViewmodel).toBe(viewmodel.lighting);

    const gpu = new WebGPURenderer({ canvas: { width: 1, height: 1, style: {} } as unknown as HTMLCanvasElement });
    (gpu as unknown as { hasCompatibility(): boolean; hasFeature(): boolean }).hasCompatibility = () => true;
    (gpu as unknown as { hasCompatibility(): boolean; hasFeature(): boolean }).hasFeature = () => true;
    const backend = gpu.backend as unknown as { renderer: unknown; device: unknown };
    backend.renderer = gpu;
    backend.device = { limits: { maxStorageBufferBindingSize: 134_217_728, maxUniformBufferBindingSize: 65_536 } };
    const probeMesh = new SkinnedMesh(meshes[0]!.geometry, material);
    probeMesh.bind(meshes[0]!.skeleton);
    const builder = new WGSLNodeBuilder(probeMesh, gpu) as unknown as {
      camera: PerspectiveCamera;
      build(): void;
      vertexShader: string;
      fragmentShader: string;
    };
    builder.camera = new PerspectiveCamera();
    builder.build();
    expect(builder.vertexShader).toContain('skinIndex');
    expect(builder.fragmentShader).toContain('textureSampleCompare');
    viewmodel.update({ player: player(), tick: 100, cameraToWorld: CAMERA, leftHanded: true,
      bobSway: new Matrix4().makeTranslation(1, 2, 3) });
    const left = viewmodel.getMuzzleAttachment()!;
    expect(left.determinant()).toBeLessThan(0);
    expect(new Vector3().setFromMatrixPosition(left).toArray()).toEqual([-7.5, -5.5, -35]);
    viewmodel.dispose();
  });

  it('applies XYZ offsets in the camera basis to both meshes and the muzzle, with a mirrored X', () => {
    const { viewmodel, models } = setup();
    const subject = player({ motion: replayMotion({ active_weapon_entity: 10, viewmodel_fov: 64 }) });
    const gun = models.weapons.get(playerWeaponKey(subject, 'firstperson')!)!;
    viewmodel.setReplay([frame(100, subject)], TICK_RATE);
    const input = { player: subject, tick: 100, cameraToWorld: CAMERA, bobSway: new Matrix4().makeRotationZ(0.3) };
    const desktop = { fov: 60, offsetX: 1, offsetY: 1, offsetZ: -1.5 };
    const origin = (matrix: Matrix4) => new Vector3().setFromMatrixPosition(matrix);
    const tanHorizontalAt43 = () => Math.tan(viewmodel.camera.fov * Math.PI / 360) * (4 / 3);
    const sample = (overrides: Partial<ViewmodelFrame>) => {
      viewmodel.update({ ...input, ...overrides });
      const attachment = origin(viewmodel.getMuzzleAttachment()!);
      viewmodel.scene.updateMatrixWorld();
      // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- getObjectsByProperty(isMesh, true) returns only Mesh instances behind an Object3D[] signature
      const meshes = viewmodel.scene.getObjectsByProperty('isMesh', true) as Mesh[];
      const weapon = meshes.find((mesh) => mesh.geometry.getAttribute('position').array === gun.positions)!;
      const arms = meshes.find((mesh) => mesh !== weapon)!;
      return [attachment, origin(weapon.matrixWorld), origin(arms.matrixWorld)];
    };
    for (const leftHanded of [false, true]) {
      const classic = sample({ leftHanded, profile: CLASSIC_VIEWMODEL_PROFILE });
      const changed = sample({ leftHanded, profile: desktop });
      for (const [index, point] of changed.entries()) {
        const distance = point.sub(classic[index]!).distanceTo(new Vector3(leftHanded ? 1.5 : -1.5, 0, -1));
        expect(distance).toBeLessThan(1e-10);
      }
      expect(tanHorizontalAt43()).toBeCloseTo(Math.tan(60 * Math.PI / 360), 10);
      expect(sample({ leftHanded })).toEqual(classic);
      expect(tanHorizontalAt43()).toBeCloseTo(Math.tan(64 * Math.PI / 360), 10);
    }
    viewmodel.dispose();
  });

  it('rotates profile placement with the recorded view kick for either hand', () => {
    const { viewmodel } = setup();
    viewmodel.setReplay([frame(100)], TICK_RATE);
    const input = { tick: 100, profile: CLASSIC_VIEWMODEL_PROFILE, cameraToWorld: CAMERA };
    for (const leftHanded of [false, true]) {
      viewmodel.update({ ...input, player: player(), leftHanded });
      const rest = new Vector3().setFromMatrixPosition(viewmodel.getMuzzleAttachment()!);
      const subject = player({ motion: replayMotion({
        active_weapon_entity: 10, aim_punch_pitch: 2, aim_punch_yaw: -2, view_punch: [1, 1, 0],
      }) });
      viewmodel.update({ ...input, player: subject, leftHanded });
      const punched = new Vector3().setFromMatrixPosition(viewmodel.getMuzzleAttachment()!);
      const expected = rest.applyAxisAngle(new Vector3(1, 0, 0), -Math.PI / 180)
        .applyAxisAngle(new Vector3(0, 1, 0), Math.PI / 180);
      expect(punched.distanceTo(expected)).toBeLessThan(1e-10);
    }
    viewmodel.dispose();
  });

  it('poses a stock replacement registered under the active economy key', () => {
    const { viewmodel, models } = setup();
    const stock = models.weapons.get(playerWeaponKey(player(), 'firstperson')!)!;
    const skinned = player({ weapon_paint: { kit: 44, seed: 21, wear: 0.17 } });
    viewmodel.setModels({ ...models, weapons: new Map([[playerWeaponKey(skinned, 'firstperson')!, stock]]) });
    viewmodel.setReplay([frame(100, skinned)], TICK_RATE);
    expect(viewmodel.update({ player: skinned, tick: 100, cameraToWorld: CAMERA })).toBe(true);
    expect(viewmodel.isVisible).toBe(true);
    expect(viewmodel.getMuzzleAttachment()).not.toBeNull();
    viewmodel.dispose();
  });

  it('samples the secondary using the fire phase and reproduces exact matrices after random seeks', () => {
    const { viewmodel } = setup();
    viewmodel.setReplay([frame(100), frame(112, player(), 104), frame(160)], TICK_RATE);
    const at = (tick: number) => {
      viewmodel.update({ player: player(), tick, cameraToWorld: CAMERA });
      return viewmodel.getMuzzleAttachment()!.clone().elements;
    };
    const idle = at(103.5);
    expect(at(104)).toEqual(idle);
    const half = at(120);
    // Half of both 4 units of primary motion and 2 of secondary, despite the
    // secondary having a different sample rate and duration.
    expect(half[14]).toBeCloseTo(idle[14] + 3);
    expect(at(160)).toEqual(idle);
    expect(at(120)).toEqual(half);
    expect(at(109.25)[14]).toBeGreaterThan(idle[14]);
    expect(at(120)).toEqual(half);
    viewmodel.dispose();
  });

  it('hides attachments for a scope, exact death, unready appearance and subject loss', () => {
    const { viewmodel, models } = setup();
    viewmodel.setReplay([frame(100), frame(116, player({ alive: false })), frame(120)], TICK_RATE, {
      hurtEvents: [], grenadeThrowEvents: [], deathEvents: [{ tick: 108, victim_player_id: 'p', attacker_player_id: null, weapon_item: 7,
        hitgroup: 1, headshot: true, penetrated: 0, noscope: false, throughsmoke: false }],
    });
    const update = (tick: number, subject: ReplayPlayerRecord | null = player(), hideViewModel = false) => {
      viewmodel.update({ player: subject, tick, cameraToWorld: CAMERA, hideViewModel });
      return viewmodel.getMuzzleAttachment();
    };
    expect(update(106)).not.toBeNull();
    expect(update(106, player(), true)).toBeNull();
    expect(update(110)).toBeNull();
    expect(update(120)).not.toBeNull();
    expect(update(106, null)).toBeNull();
    viewmodel.setModels({ ...models, weapons: new Map() });
    expect(update(106)).toBeNull();
    viewmodel.dispose();
  });
});

it('requests role-specific arms and the equipped and next weapon while retaining glove and paint data', () => {
  const weapon_paint = { kit: 44, seed: 661, wear: 0.12 };
  const request = viewmodelAssetNeeds(player({ weapon_paint, inventory: { glove: { item: 5030, active: false, attributes: [], name: null },
    mesh_group_mask: '4', weapons: [] } }), player({ weapon_item: 9 }));
  expect([...request.appearances!][0]).toEqual({ character: 5036, glove: { item: 5030, paint: null }, meshGroupMask: null, role: 'firstperson' });
  expect([...request.weapons]).toEqual([{ item: 7, paint: weapon_paint, role: 'firstperson' },
    { item: 9, paint: null, role: 'firstperson' }]);
});

it.skipIf(process.env['VIBE_PLAYER_OUT'] === undefined)('poses installed AK and AWP assets with their 56-bone arms and PBR', () => {
  const file = (name: string) => Uint8Array.from(readFileSync(join(process.env['VIBE_PLAYER_OUT']!, name))).buffer;
  const kit = readPlayerKit(file('player_kit.vpkt'));
  const arms = readSkinnedModel(file('agent_5036_firstperson_gloves.vskm'), 'agent', 'firstperson');
  const viewmodel = new FirstPersonViewmodelRenderer(() => true, playerLightingUniforms());
  for (const item of [7, 9]) {
    const subject = player({ weapon_item: item });
    const gun = readSkinnedModel(file(`weapon_${item}_FirstPerson.vskm`), 'weapon', 'firstperson');
    viewmodel.setModels({ kit, agents: new Map([[playerAgentKey(subject, 'firstperson')!, arms]]),
      weapons: new Map([[playerWeaponKey(subject, 'firstperson')!, gun]]) });
    viewmodel.setReplay([frame(100, subject), frame(112, subject, 104), frame(154, subject), frame(162, subject)], TICK_RATE);
    const at = (tick: number) => {
      viewmodel.update({ player: subject, tick, cameraToWorld: CAMERA });
      const muzzle = new Vector3().setFromMatrixPosition(viewmodel.getMuzzleAttachment()!);
      expect(muzzle.z).toBeLessThan(-viewmodel.camera.near);
      expect(muzzle.z).toBeGreaterThan(-viewmodel.camera.far);
      return viewmodel.getShellEjectAttachment()!.clone().elements;
    };
    const idle = at(103);
    const { renderer } = apertureRenderer();
    viewmodel.render(renderer as unknown as WebGPURenderer, 1728, 972);
    const centroid = (leftHanded: boolean) => {
      viewmodel.update({ player: subject, tick: 103, cameraToWorld: CAMERA, leftHanded });
      return weaponCentroid(viewmodel, gun.positions);
    };
    expectWeaponPlacement(centroid(false), centroid(true));
    const firing = at(item === 9 ? 149 : 110);
    expect(firing.every(Number.isFinite)).toBe(true);
    expect(firing).not.toEqual(idle);
    at(160);
    expect(at(item === 9 ? 149 : 110)).toEqual(firing);
    expect(gun.materials.some(({ normal, roughnessMetalness, occlusion }) => normal !== null && roughnessMetalness !== null && occlusion !== null)).toBe(true);
  }
  viewmodel.dispose();
});

it.skipIf(process.env['VIBE_PLAYER_OUT'] === undefined)('keeps FalleN’s installed charm ring attached to the AK handguard during 1P motion', () => {
  const file = (name: string) => Uint8Array.from(readFileSync(join(process.env['VIBE_PLAYER_OUT']!, name))).buffer;
  const kit = readPlayerKit(file('player_kit.vpkt'));
  const arms = readSkinnedModel(file('agent_5036_firstperson_gloves.vskm'), 'agent', 'firstperson');
  const gun = readSkinnedModel(file('weapon_7_fallen_FirstPerson.vskm'), 'weapon', 'firstperson');
  const anchor = new Vector3(10.359958, 0.4334462, 3.7355866);
  const nameTag = gun.materials.findIndex(({ label }) => label === 'nameTag');
  expect(nameTag).toBeGreaterThan(0);
  const candidates = (first: number, last: number) => new Set(gun.draws
    .filter(({ material }) => material >= first && material < last)
    .flatMap(({ first, count }) => [...gun.indices.subarray(first, first + count)]));
  const nearest = (vertices: ReadonlySet<number>) => {
    let nearestIndex = -1;
    let nearestDistance = Infinity;
    const candidate = new Vector3();
    for (const index of vertices) {
      const distance = candidate.fromArray(gun.positions, index * 3).distanceTo(anchor);
      if (distance >= nearestDistance) continue;
      nearestDistance = distance;
      nearestIndex = index;
    }
    return { index: nearestIndex, distance: nearestDistance };
  };
  const handguard = nearest(candidates(0, nameTag));
  const charmVertices = [...candidates(nameTag + 1, gun.materials.length)];
  const ring = nearest(new Set(charmVertices));
  const pendant = charmVertices.find((vertex) => gun.positions[vertex * 3 + 2]! < anchor.z - 1)!;
  const joint = gun.attachments.get('vibe_charm_swing')!.boneIndex;
  const parent = gun.skeleton.parents[joint]!;
  expect(handguard.distance).toBeLessThan(0.05);
  expect(ring.distance).toBeLessThan(0.15);

  const subject = player();
  const viewmodel = new FirstPersonViewmodelRenderer(() => true, playerLightingUniforms());
  viewmodel.setModels({ kit, agents: new Map([[playerAgentKey(subject, 'firstperson')!, arms]]),
    weapons: new Map([[playerWeaponKey(subject, 'firstperson')!, gun]]) });
  viewmodel.setReplay([frame(100, subject), frame(112, subject, 104), frame(154, subject)], TICK_RATE);
  const pose = (tick: number, leftHanded: boolean) => {
    viewmodel.update({ player: subject, tick, cameraToWorld: CAMERA, leftHanded });
    const mesh = viewmodel.scene.getObjectsByProperty('isSkinnedMesh', true)
      .find((object): object is SkinnedMesh => object instanceof SkinnedMesh && object.geometry.getAttribute('position').array === gun.positions)!;
    const posedVertex = (index: number) => mesh.getVertexPosition(index, new Vector3()).applyMatrix4(mesh.matrixWorld);
    const posedRing = posedVertex(ring.index);
    expect(posedRing.distanceTo(posedVertex(handguard.index))).toBeLessThan(0.15);
    const parentBind = mesh.skeleton.bones[parent]!.matrixWorld.clone().invert();
    return { ring: posedRing, pendant: mesh.getVertexPosition(pendant, new Vector3()).applyMatrix4(parentBind) };
  };
  try {
    const idle = pose(103, false);
    const firing = pose(110, false);
    expect(firing.ring.distanceTo(idle.ring)).toBeGreaterThan(0.01);
    expect(firing.pendant.distanceTo(idle.pendant)).toBeGreaterThan(0.01);
    pose(110, true);
    expect(pose(110, false)).toEqual(firing);
  } finally {
    viewmodel.dispose();
  }
});

describe('first-person animation selection', () => {
  const rig = createPoseRig(kitWithActions());
  function select(frames: readonly ReplayFrameRecord[], tick: number, events?: PlayerReplayEvents) {
    const subject = frames[frameIndexAtTick(frames, tick)]!.players[0]!;
    const result: ViewmodelAction = { clip: null, idle: null, age: 0, idleAge: 0 };
    viewmodelMotionAt(rig, playerMotion(rig, frames, TICK_RATE, events), subject, tick, TICK_RATE, result);
    return [result.clip?.name, result.age];
  }
  const armed = (motion: Partial<NonNullable<ReplayPlayerRecord['motion']>>, item = 7) =>
    player({ weapon_item: item, motion: replayMotion({ active_weapon_entity: 10, ...motion }) });

  it('selects empty fire and reload and deploys on a same-item handle change', () => {
    const frames = [frame(100, armed({ active_weapon_ammo: 1 })), frame(108, armed({ active_weapon_ammo: 0 }), 106),
      frame(124, armed({ reloading: true, active_weapon_ammo: 0 })), frame(132, armed({ active_weapon_entity: 11 }))];
    expect(select(frames, 105.75)).toEqual(['mock_viewmodel_idle', 0]);
    expect(select(frames, 106.5)).toEqual(['shoot_empty', 0.5 / TICK_RATE]);
    expect(select(frames, 126)).toEqual(['reload_empty', 2 / TICK_RATE]);
    expect(select(frames, 132)).toEqual(['draw', 0]);
  });

  it('uses observed silencer edges and can seed a pending bolt cycle at a clip boundary', () => {
    const frames = [frame(100, armed({ silencer_on: true }, 61)), frame(108, armed({ silencer_on: false }, 61)),
      frame(120, armed({ silencer_on: true }, 61)), frame(132, armed({ active_weapon_entity: 22, needs_bolt_action: true }, 9))];
    expect(select(frames, 108)).toEqual(['silencer_detach', 0]);
    expect(select(frames, 124)).toEqual(['silencer_attach', 4 / TICK_RATE]);
    expect(select(frames, 132)).toEqual(['shoot', 0.5 * 0.375]);
  });

  it('holds grenade pull and charge and switches to the exact underhand release tick', () => {
    const frames = [frame(100, armed({}, 44)), frame(104, armed({ pin_pulled: true, throw_strength: 0.2 }, 44)),
      frame(176, armed({ throw_strength: 0.2 }, 44))];
    const events: PlayerReplayEvents = { hurtEvents: [], deathEvents: [],
      grenadeThrowEvents: [{ tick: 168, player_id: 'p', kind: 'he', strength: 0.2 }] };
    expect(select(frames, 104, events)).toEqual(['pullpin', 0]);
    expect(select(frames, 144, events)).toEqual(['throwcharge_low', 0.125]);
    expect(select(frames, 168, events)).toEqual(['throw_underhand', 0]);
  });

  it('selects an evidenced knife hit and alternates Dual Berettas deterministically', () => {
    const knifeFrames = [frame(100, armed({}, 42)), frame(108, armed({}, 42), 105)];
    const events: PlayerReplayEvents = { deathEvents: [], grenadeThrowEvents: [],
      hurtEvents: [{ tick: 106, attacker_player_id: 'p', victim_player_id: 'v', hitgroup: 2, damage: 75, headshot: false, armor_damage: 0 }] };
    expect(select(knifeFrames, 105, events)).toEqual(['heavy_hit', 0]);
    expect(select(knifeFrames, 105)).toEqual(['light_miss', 0]);
    const elite = [frame(100, armed({}, 2)), frame(108, armed({}, 2), 105), frame(116, armed({}, 2), 113)];
    expect(select(elite, 106)).toEqual(['shoot_left', 1 / TICK_RATE]);
    expect(select(elite, 114)).toEqual(['shoot_right', 1 / TICK_RATE]);
  });
});

