import { fireEvent, screen, waitFor } from '@testing-library/react';
import { useState } from 'react';
import { expect, it, vi } from 'vitest';

import fixture from '../../dev/fixtures/camera-preview';
import { renderInteractive } from '../../test/render';
import { CameraPreviewViewport } from './CameraPreviewViewport';
import { poseFromSample, sampleFromPose, type FreeCameraKey } from './freeCamera';
import { FreeCameraOverlay } from './FreeCameraOverlay';
import { setNativeScene3DApiForTests } from './nativeScene3d';
import { makeMockApi, setupScene3DCanvasMocks } from './scene3dView/test/scene3dTestHarness';

setupScene3DCanvasMocks();
const pose = { tick: 100, x: 10, y: 20, z: 30, yaw: 72, pitch: -22, roll: 32, fov: 90 };

it('round trips the Source angles including roll', () => {
  const key = poseFromSample(sampleFromPose(pose, 0));
  expect(key.yaw).toBeCloseTo(pose.yaw);
  expect(key.pitch).toBeCloseTo(pose.pitch);
  expect(key.roll).toBeCloseTo(pose.roll);
});

it('renders the latest drag pose without reloading the map or replay and commits once', async () => {
  const api = {
    ...makeMockApi(),
    loadReplay: vi.fn().mockResolvedValue({ startTick: 100, endTick: 500, tickRate: 64, frameCount: 100 }),
    unloadReplay: vi.fn().mockResolvedValue(undefined),
    setReplayControl: vi.fn().mockResolvedValue(null),
  };
  setNativeScene3DApiForTests(api);
  const onCommit = vi.fn();
  function Preview() {
    const [draft, onPreview] = useState<FreeCameraKey | null>(null);
    return <CameraPreviewViewport preview={fixture.preview} sourceTimeSeconds={0}
      freeCamera={{ pose: draft ?? pose, previewing: draft !== null, onPreview, onCommit }} />;
  }
  renderInteractive(<Preview />);
  await waitFor(() => expect(api.renderFrame).toHaveBeenCalled());
  expect(api.setReplayControl.mock.lastCall?.[1].view).not.toHaveProperty("livePose");
  const target = screen.getByRole('application', { name: '自由摄像机' });
  fireEvent.pointerDown(target, { pointerId: 1, clientX: 10, altKey: true });
  fireEvent.pointerMove(target, { pointerId: 1, clientX: 30 });
  fireEvent.pointerMove(target, { pointerId: 1, clientX: 50 });
  const result = { ...pose, roll: 42 };
  await waitFor(() => expect(api.setReplayControl.mock.lastCall?.[1].view.livePose).toEqual(result));
  expect(api.renderFrame).toHaveBeenLastCalledWith(expect.anything(), 800, 600);
  expect(onCommit).not.toHaveBeenCalled();
  fireEvent.pointerUp(target, { pointerId: 1 });
  expect(onCommit).toHaveBeenCalledExactlyOnceWith(result);
  expect(api.loadMap).toHaveBeenCalledTimes(1);
  expect(api.loadReplay).toHaveBeenCalledTimes(1);
});

it('cancels drags, groups held keys and debounces FOV edits', async () => {
  const onPreview = vi.fn(), onCommit = vi.fn();
  renderInteractive(<FreeCameraOverlay control={{ pose, previewing: false, onPreview, onCommit }} />);
  const target = screen.getByRole('application');
  fireEvent.pointerDown(target, { pointerId: 2, button: 2 });
  fireEvent.pointerMove(target, { pointerId: 2, clientY: 4 });
  expect(onPreview.mock.lastCall![0].z).toBeLessThan(pose.z);
  fireEvent.pointerCancel(target, { pointerId: 2 });
  expect(onPreview).toHaveBeenLastCalledWith(null);
  expect(onCommit).not.toHaveBeenCalled();
  fireEvent.keyDown(target, { code: 'KeyW' });
  fireEvent.keyDown(target, { code: 'KeyD' });
  fireEvent.keyUp(target, { code: 'KeyW' });
  expect(onCommit).not.toHaveBeenCalled();
  fireEvent.keyUp(target, { code: 'KeyD' });
  expect(onCommit).toHaveBeenCalledTimes(1);
  fireEvent.wheel(target, { deltaY: -100 });
  fireEvent.wheel(target, { deltaY: -100 });
  await waitFor(() => expect(onCommit).toHaveBeenLastCalledWith({ ...pose, fov: 86 }));
  expect(onCommit).toHaveBeenCalledTimes(2);
});
