// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest';
import { Box3, Scene, Vector3 } from 'three';

import type { CameraSample, ReplayFrameRecord, ReplayPlayerRecord } from '../../shared/desktop/dto';
import { CAMERA_CONFIG } from './scene3dConstants';
import { SceneCameraRig } from './SceneCameraRig';
import type { Scene3DState } from './types';

function makePlayer(overrides: Partial<ReplayPlayerRecord> = {}): ReplayPlayerRecord {
  return {
    id: 'p1',
    name: 'Player One',
    team: 'A',
    position: [100, 200, 10],
    yaw: 0,
    pitch: 0,
    health: 100,
    armor: 100,
    alive: true,
    weapon: 'ak47',
    input: null,
    side: 'T',
    character: null,
    duck: 0,
    weapon_item: 7,
    weapon_paint: null,
    ...overrides,
  };
}

function makeState(overrides: Partial<Scene3DState> = {}): Scene3DState {
  const frames: ReplayFrameRecord[] = [{
    tick: 100,
    players: [makePlayer()],
    projectiles: [],
    bomb: null,
  }];
  return {
    frames,
    heDetonations: [],
    bulletTraces: [],
    tick: 100,
    readTick: null,
    tickRate: 64,
    playing: true,
    selectedPlayerId: 'p1',
    mode: 'free',
    cameraSamples: null,
    cameraAspectRatio: 16 / 9,
    cameraDiagnostics: null,
    showPlayers: true,
    showUtilities: true,
    showBomb: true,
    cutaway: false,
    ...overrides,
  };
}

const rigs: SceneCameraRig[] = [];

function createRig(onInvalidate = vi.fn()) {
  const canvas = document.createElement('canvas');
  document.body.append(canvas);
  const scene = new Scene();
  const rig = new SceneCameraRig(canvas, scene, onInvalidate);
  rigs.push(rig);
  return { canvas, scene, rig, onInvalidate };
}

afterEach(() => {
  rigs.splice(0).forEach((rig) => rig.dispose());
  document.body.replaceChildren();
});

describe('SceneCameraRig', () => {
  it('damps orbit/reset transitions smoothly and settles to idle without burning frames', () => {
    const { rig, onInvalidate } = createRig();
    const state = makeState();
    const player = state.frames[0]!.players[0]!;

    rig.resetView(player, null, null, false);
    const settledPos = rig.camera.position.clone();
    expect(rig.isFramed).toBe(true);
    expect(rig.updateCamera(state, 100, 1 / 60, player, false).controlsMoved).toBe(false);

    // Smooth orbit transition moves incrementally over multiple frames and eventually settles.
    onInvalidate.mockClear();
    void rig.controls.rotate(Math.PI / 4, 0, true);
    expect(onInvalidate).toHaveBeenCalled();

    let steps = 0;
    let moved = true;
    while (moved && steps < 300) {
      moved = rig.updateCamera(state, 100, 1 / 60, player, false).controlsMoved;
      steps += 1;
    }
    expect(steps).toBeGreaterThan(2);
    expect(steps).toBeLessThan(300);
    expect(moved).toBe(false);
    expect(rig.camera.position.distanceTo(settledPos)).toBeGreaterThan(50);

    // Smooth resetView returns back toward the framed overview position.
    rig.resetView(player, null, null, true);
    let resetSteps = 0;
    let resetMoved = true;
    while (resetMoved && resetSteps < 300) {
      resetMoved = rig.updateCamera(state, 100, 1 / 60, player, false).controlsMoved;
      resetSteps += 1;
    }
    expect(resetSteps).toBeGreaterThan(2);
    expect(rig.camera.position.distanceTo(settledPos)).toBeLessThan(1);
  });

  it('supports arrow-key panning when controls are enabled and ignores keys in camera mode', () => {
    const { canvas, rig, onInvalidate } = createRig();
    const state = makeState();
    const player = state.frames[0]!.players[0]!;
    rig.resetView(player, null, null, false);
    const beforeTarget = rig.controls.getTarget(new Vector3());

    onInvalidate.mockClear();
    canvas.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', cancelable: true }));
    expect(onInvalidate).toHaveBeenCalled();
    for (let i = 0; i < 120; i += 1) rig.updateCamera(state, 100, 1 / 60, player, false);
    const afterTarget = rig.controls.getTarget(new Vector3());
    expect(afterTarget.distanceTo(beforeTarget)).toBeGreaterThan(10);

    // In camera mode controls are disabled so arrow keys do not trigger pan.
    rig.updateCamera(makeState({ mode: 'camera' }), 100, 1 / 60, player, true);
    onInvalidate.mockClear();
    canvas.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowLeft', cancelable: true }));
    expect(onInvalidate).not.toHaveBeenCalled();
  });

  it('frames map bounds via fitToBox when no player or camera samples exist', () => {
    const { rig } = createRig();
    const bounds = new Box3(new Vector3(-1000, -100, -1000), new Vector3(1000, 300, 1000));
    rig.resetView(undefined, null, bounds, false);
    const target = rig.controls.getTarget(new Vector3());
    expect(target.x).toBeCloseTo(0);
    expect(target.y).toBeCloseTo(100);
    expect(target.z).toBeCloseTo(0);
    expect(rig.controls.distance).toBeGreaterThan(1000);
  });

  it('tracks moving players in follow mode and switches cleanly to and from camera mode', () => {
    const { rig } = createRig();
    const pStart = makePlayer({ position: [0, 0, 0], yaw: 0 });
    const pMoved = makePlayer({ position: [200, 0, 0], yaw: 0 });
    const followState = makeState({ mode: 'follow' });

    rig.updateCamera(followState, 100, 1 / 60, pStart, true);
    const targetAtStart = rig.controls.getTarget(new Vector3(), true);
    expect(targetAtStart.x).toBeCloseTo(0);
    expect(targetAtStart.y).toBeCloseTo(CAMERA_CONFIG.followTargetHeight);

    rig.updateCamera(followState, 101, 1 / 60, pMoved, true);
    const targetAtMoved = rig.controls.getTarget(new Vector3(), true);
    expect(targetAtMoved.x).toBeCloseTo(200);

    // Switching to camera mode places the camera at the planned sample and disables controls.
    const sample: CameraSample = {
      tick: 101,
      timeSeconds: 0,
      position: { x: 50, y: -20, z: 90 },
      quaternion: [0, 0, 0, 1],
      fov: 80,
    };
    const camResult = rig.updateCamera(
      makeState({ mode: 'camera', cameraSamples: [sample] }),
      101,
      1 / 60,
      pMoved,
      true,
    );
    expect(camResult.active).toBe(true);
    expect(rig.controls.enabled).toBe(false);
    expect(rig.camera.position.x).toBeCloseTo(50);

    // Leaving camera mode restores Y-up, default FOV, and marks reframing needed.
    rig.onModeOrSelectionChanged('camera');
    expect(rig.camera.up.toArray()).toEqual([0, 1, 0]);
    expect(rig.camera.fov).toBe(CAMERA_CONFIG.defaultFov);
    expect(rig.isFramed).toBe(false);
  });

  it('detects smooth playback exposure steps vs camera cuts and paused redraws', () => {
    const { rig } = createRig();
    const playing = makeState({ playing: true });
    const paused = makeState({ playing: false });

    rig.camera.position.set(0, 100, 0);
    expect(rig.exposureStep(playing, 100)).toBeNull();

    // Smooth single-tick playback movement.
    rig.camera.position.set(10, 100, 0);
    expect(rig.exposureStep(playing, 101)).toBeCloseTo(1 / 64);

    // Large jump (> 128 units) signals a camera cut -> null.
    rig.camera.position.set(500, 100, 0);
    expect(rig.exposureStep(playing, 102)).toBeNull();

    // Same tick with no camera change holds exposure (0).
    expect(rig.exposureStep(paused, 102)).toBe(0);

    // Same tick with camera motion snaps exposure -> null.
    rig.camera.position.set(501, 100, 0);
    expect(rig.exposureStep(paused, 102)).toBeNull();
  });
});
