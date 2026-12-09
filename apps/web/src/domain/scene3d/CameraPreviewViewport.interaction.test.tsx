import { cleanup, fireEvent, screen } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import fixture from '../../dev/fixtures/camera-preview';
import { renderInteractive } from '../../test/render';
import { CameraPreviewViewport } from './CameraPreviewViewport';
import type { Scene3DView } from './Scene3DView';

const seam = vi.hoisted(() => ({ replay: vi.fn(), scene: vi.fn() }));
const dynamicProps = [{ id: 1, kind: 'breakable', spawn_origin: [0, 0, 0], spawn_angles: [0, 0, 0], name: null, states: [] }];
const replay = { frames: [], fidelity: { dynamic_props: dynamicProps } };
vi.mock('../../data/match', () => ({ useCameraReplay: seam.replay }));
vi.mock('./Scene3DView', () => ({ Scene3DView: (props: Parameters<typeof Scene3DView>[0]) => {
  seam.scene(props);
  return <div data-testid="scene" />;
} }));

beforeEach(() => {
  vi.clearAllMocks();
  seam.replay.mockReturnValue({ data: replay, isError: false, refetch: vi.fn() });
});
afterEach(cleanup);

it('uses the exact native plan and samples the owner clock without advancing it', () => {
  let time = 0.25;
  const presented = vi.fn();
  renderInteractive(<CameraPreviewViewport preview={fixture.preview} sourceTimeSeconds={time}
    readSourceTime={() => time} playbackRate={1.5} onFramePresented={presented} />);
  expect(seam.replay).toHaveBeenCalledWith(fixture.preview.replay);
  const scene = seam.scene.mock.lastCall![0] as Parameters<typeof Scene3DView>[0];
  expect(scene.replaySource).toEqual({ kind: 'run', runId: fixture.preview.replay.producerRunId });
  expect(scene.playbackRate).toBe(1.5);
  expect(scene.cameraSamples).toBe(fixture.preview.plan.samples);
  expect(scene.cameraDiagnostics).toBe(fixture.preview.plan.diagnostics);
  expect(scene.cameraAspectRatio).toBe(fixture.preview.aspectRatio);
  expect(scene.dynamicProps).toBe(dynamicProps);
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

it('does not present stale scene data after the source request fails', () => {
  const retry = vi.fn();
  seam.replay.mockReturnValue({ data: replay, isError: true, error: new Error('Source unavailable'), refetch: retry });
  renderInteractive(<CameraPreviewViewport preview={fixture.preview} sourceTimeSeconds={0} />);
  expect(screen.getByRole('alert').textContent).toContain('Source unavailable');
  expect(screen.queryByTestId('scene')).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: '重试' }));
  expect(retry).toHaveBeenCalledTimes(1);
});

it('keeps the previous presented pool surface mounted when its shared source refresh fails', () => {
  seam.replay.mockReturnValue({ data: replay, isError: true, error: new Error('Source unavailable'), refetch: vi.fn() });
  renderInteractive(<CameraPreviewViewport preview={fixture.preview} sourceTimeSeconds={0.25} presented active={false} />);
  expect(screen.getByTestId('scene')).toBeTruthy();
  expect(seam.scene.mock.lastCall![0]).toMatchObject({ presented: true, active: false });
  expect(screen.queryByRole('alert')).toBeNull();
});
