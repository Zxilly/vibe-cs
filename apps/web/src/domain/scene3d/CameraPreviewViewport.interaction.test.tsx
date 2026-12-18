import { cleanup, fireEvent, screen } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import fixture from '../../dev/fixtures/camera-preview';
import { renderInteractive } from '../../test/render';
import { CameraPreviewViewport } from './CameraPreviewViewport';
import type { Scene3DView } from './Scene3DView';

const seam = vi.hoisted(() => ({ scene: vi.fn() }));
vi.mock('./Scene3DView', () => ({ Scene3DView: (props: Parameters<typeof Scene3DView>[0]) => {
  seam.scene(props);
  return <div data-testid="scene" />;
} }));

beforeEach(() => {
  vi.clearAllMocks();
});
afterEach(cleanup);

it('uses the exact native plan and samples the owner clock without advancing it', () => {
  let time = 0.25;
  const presented = vi.fn();
  renderInteractive(<CameraPreviewViewport preview={fixture.preview} sourceTimeSeconds={time}
    readSourceTime={() => time} playbackRate={1.5} onFramePresented={presented} />);
  const scene = seam.scene.mock.lastCall![0] as Parameters<typeof Scene3DView>[0];
  expect(scene.replaySource).toEqual({ kind: 'run', runId: fixture.preview.replay.producerRunId });
  expect(scene.playbackRate).toBe(1.5);
  expect(scene.cameraSamples).toBe(fixture.preview.plan.samples);
  expect(scene.cameraDiagnostics).toBe(fixture.preview.plan.diagnostics);
  expect(scene.cameraAspectRatio).toBe(fixture.preview.aspectRatio);
  expect(scene).not.toHaveProperty('frames');
  expect(scene).not.toHaveProperty('dynamicProps');
  expect(scene.tick).toBe(116);
  expect(scene.readTick!()).toBe(116);
  time = 0.5;
  expect(scene.readTick!()).toBe(132);
  expect(presented).not.toHaveBeenCalled();
  scene.onFramePresented!(132);
  expect(presented).toHaveBeenCalledWith(0.5);
  time = 100;
  expect(scene.readTick!()).toBe(fixture.preview.endTick);
});

it('keeps POV attached to observed player poses with no generated path', () => {
  renderInteractive(<CameraPreviewViewport preview={{ ...fixture.preview, plan: null }} sourceTimeSeconds={0} />);
  expect(seam.scene.mock.lastCall![0]).toMatchObject({ initialMode: 'camera', selectedPlayerId: 'target', cameraSamples: null, cameraDiagnostics: null });
});

it('routes scrubbing to its owner instead of keeping a second playback position', () => {
  const seek = vi.fn();
  renderInteractive(<CameraPreviewViewport preview={fixture.preview} sourceTimeSeconds={0.25} onSourceTimeChange={seek} />);
  const slider = screen.getByRole('slider', { name: '预演位置' });
  fireEvent.keyDown(slider, { key: 'End' });
  expect(seek).toHaveBeenCalledWith(0.75);
  expect(slider.getAttribute('aria-valuenow')).toBe('0.25');
});

it('limits an inspector preview to the clip source trim rather than offering unreachable capture handles', () => {
  renderInteractive(<CameraPreviewViewport preview={fixture.preview} sourceTimeSeconds={0.25}
    readSourceTime={() => 1} sourceRange={{ start: 0.125, end: 0.5 }} onSourceTimeChange={() => {}} />);
  const slider = screen.getByRole('slider', { name: '预演位置' });
  expect(slider.getAttribute('aria-valuemin')).toBe('0.125');
  expect(slider.getAttribute('aria-valuemax')).toBe('0.5');
  const scene = seam.scene.mock.lastCall![0] as Parameters<typeof Scene3DView>[0];
  expect(scene.readTick!()).toBe(132);
});

it('keeps a frozen camera mounted without replaying the last drag', () => {
  renderInteractive(<CameraPreviewViewport preview={fixture.preview} sourceTimeSeconds={0}
    active={false} presented />);
  expect(seam.scene.mock.lastCall![0]).toMatchObject({
    presented: true, active: false, playing: false, freeCamera: undefined,
    replaySource: { kind: 'run', runId: fixture.preview.replay.producerRunId },
  });
});

it('samples authored cubic free-camera keys directly for live 3D preview', () => {
  const linearKeys = [
    { tick: 100, x: 0, y: 0, z: 0, yaw: 0, pitch: 0, roll: 0, fov: 90 },
    { tick: 148, x: 100, y: 0, z: 0, yaw: 90, pitch: 0, roll: 0, fov: 70 },
  ];
  const cubicKeys = linearKeys.map((key) => ({ ...key, interpolation: 'cubic' as const }));

  const { rerender } = renderInteractive(
    <CameraPreviewViewport preview={fixture.preview} freeCameraKeys={linearKeys} sourceTimeSeconds={0.25} />,
  );
  const linearSamples = (seam.scene.mock.lastCall![0] as Parameters<typeof Scene3DView>[0]).cameraSamples!;
  const linearQuarter = linearSamples.find((sample) => Math.abs(sample.tick - 112) < 1.5)!;

  rerender(
    <CameraPreviewViewport preview={fixture.preview} freeCameraKeys={cubicKeys} sourceTimeSeconds={0.25} />,
  );
  const cubicSamples = (seam.scene.mock.lastCall![0] as Parameters<typeof Scene3DView>[0]).cameraSamples!;
  const cubicQuarter = cubicSamples.find((sample) => Math.abs(sample.tick - 112) < 1.5)!;

  expect(cubicQuarter.position.x).toBeLessThan(linearQuarter.position.x - 5);
});
