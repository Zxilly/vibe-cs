import { cleanup, screen, waitFor } from '@testing-library/react';
import type * as ReactModule from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import cameraFixture from '../../dev/fixtures/camera-preview';
import { PREVIEW_PROJECT } from '../../dev/projectFixtures';
import { DesktopClientProvider, type DesktopClient } from '../../data/desktopClient';
import { renderInteractive } from '../../test/render';
import type { Scene3DView } from '../scene3d/Scene3DView';
import { PooledCameraPreview } from './PooledCameraPreview';

const seam = vi.hoisted(() => ({
  replay: { frames: [] },
  mounts: 0,
  props: null as Parameters<typeof Scene3DView>[0] | null,
  preview: vi.fn(),
  map: vi.fn(),
}));
vi.mock('../../data/match', () => ({ useCameraReplay: () => ({ data: seam.replay, isError: false }) }));
vi.mock('../scene3d/Scene3DView', async () => {
  const { useEffect } = await vi.importActual<typeof ReactModule>('react');
  return { Scene3DView: (props: Parameters<typeof Scene3DView>[0]) => {
    // A mount is a new Scene3DRenderer: a WebGL context, map upload and shader compile.
    useEffect(() => { seam.mounts += 1; }, []);
    seam.props = props;
    return <canvas data-testid="scene" />;
  } };
});

beforeEach(() => {
  seam.mounts = 0;
  seam.props = null;
  seam.map.mockReset().mockReturnValue(new Promise(() => {}));
  seam.preview.mockReset().mockImplementation(async (projectId: string, clipId: string, revision: number) => ({
    ...cameraFixture, projectId, clipId, revision,
    preview: { ...cameraFixture.preview, startTick: revision * 1000, endTick: revision * 1000 + 384 },
  }));
});
afterEach(cleanup);

const clip = PREVIEW_PROJECT.document.tracks[0]!.clips[0]!;

function slot(revision: number, onReady: () => void = () => {}, { rendered = true, target = true, presented = true } = {}) {
  return <DesktopClientProvider client={{ getProjectCameraPreview: seam.preview, getMapSceneBinary: seam.map } as unknown as DesktopClient}>
    <PooledCameraPreview projectId={PREVIEW_PROJECT.id} entry={{ clip, revision }} rendered={rendered} target={target} presented={presented}
      timelineTimeSeconds={1} readTimelineTime={() => 1} onReady={onReady} projectWidth={1920} projectHeight={1080} />
  </DesktopClientProvider>;
}
const idle = { rendered: false, target: false, presented: false };
const frameTick = 1000 + cameraFixture.preview.tickRate;

it('keeps one Scene3DView across Head revisions and only hands it the new preview', async () => {
  const onReady = vi.fn();
  const view = renderInteractive(slot(1, onReady));
  const scene = await screen.findByTestId('scene');
  seam.props!.onFramePresented!(1000 + cameraFixture.preview.tickRate);
  expect(onReady).toHaveBeenCalledTimes(1);
  const before = seam.props!;
  view.rerender(slot(2, onReady));
  expect(seam.props).toMatchObject({ tick: before.tick, presented: true, active: false });
  before.onFramePresented!(1000 + cameraFixture.preview.tickRate);
  expect(onReady).toHaveBeenCalledTimes(1);
  await waitFor(() => expect(seam.props!.tick).toBe(2000 + cameraFixture.preview.tickRate));
  expect(seam.props).toMatchObject({ presented: true, active: true, mapName: before.mapName });
  seam.props!.onFramePresented!(2000 + cameraFixture.preview.tickRate);
  expect(onReady).toHaveBeenCalledTimes(2);
  expect(screen.getByTestId('scene')).toBe(scene);
  expect(seam.mounts).toBe(1);
});

it('prefetches without a renderer and waits for a fresh frame after its renderer was released', async () => {
  const onReady = vi.fn();
  const view = renderInteractive(slot(1, onReady, idle));
  await waitFor(() => expect(seam.map).toHaveBeenCalledWith(cameraFixture.preview.mapName, expect.anything()));
  expect([screen.queryByTestId('scene'), seam.mounts]).toEqual([null, 0]);
  view.rerender(slot(1, onReady, { presented: false }));
  seam.props!.onFramePresented!(frameTick);
  expect([onReady.mock.calls.length, seam.mounts]).toEqual([1, 1]);
  view.rerender(slot(1, onReady, idle));
  expect(screen.queryByTestId('scene')).toBeNull();
  view.rerender(slot(1, onReady, { presented: false }));
  expect([onReady.mock.calls.length, seam.mounts]).toEqual([1, 2]);
  seam.props!.onFramePresented!(frameTick);
  expect(onReady).toHaveBeenCalledTimes(2);
});

it('lets a renderer that still holds the requested frame report it again without drawing', async () => {
  const onReady = vi.fn();
  const view = renderInteractive(slot(1, onReady));
  await screen.findByTestId('scene');
  seam.props!.onFramePresented!(frameTick);
  view.rerender(slot(1, onReady, { target: false }));
  view.rerender(slot(1, onReady));
  expect([onReady.mock.calls.length, seam.mounts]).toEqual([2, 1]);
});
