import { act, waitFor } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';

import { renderInteractive } from '../../../test/render';
import { setNativeScene3DApiForTests, type NativeScene3DApi } from '../nativeScene3d';
import { Scene3DView } from '../Scene3DView';
import { makeFramePacket, makeMockApi, sampleFrames, setupScene3DCanvasMocks } from './test/scene3dTestHarness';

setupScene3DCanvasMocks();
afterEach(() => vi.unstubAllGlobals());

const replayProps = {
  mapName: 'de_inferno', frames: sampleFrames, bulletTraces: [], heDetonations: [], tickRate: 64, selectedPlayerId: null,
};

it('ignores React clock publications and drains only the newest live tick after a slow frame', async () => {
  const callbacks = new Map<number, FrameRequestCallback>();
  let id = 0;
  vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => {
    callbacks.set(++id, callback);
    return id;
  });
  vi.stubGlobal('cancelAnimationFrame', (handle: number) => callbacks.delete(handle));
  let liveTick = 100;
  const step = (tick: number) => act(() => {
    liveTick = tick;
    const batch = [...callbacks.values()];
    callbacks.clear();
    for (const callback of batch) callback(performance.now());
  });
  let finishFirst!: (packet: ArrayBuffer) => void;
  const first = new Promise<ArrayBuffer>((resolve) => { finishFirst = resolve; });
  const renderFrame = vi.fn<NativeScene3DApi['renderFrame']>()
    .mockReturnValueOnce(first)
    .mockResolvedValue(makeFramePacket());
  setNativeScene3DApiForTests({ ...makeMockApi(), renderFrame });
  const presented = vi.fn();
  const viewAt = (tick: number, seekRevision = 0) =>
    <Scene3DView {...replayProps} tick={tick} readTick={() => liveTick} playing
      seekRevision={seekRevision} onFramePresented={presented} />;
  const view = renderInteractive(viewAt(100));
  await waitFor(() => expect(renderFrame.mock.calls[0]?.[3]?.tick).toBe(100));

  step(101);
  step(103);
  view.rerender(viewAt(102));
  expect(renderFrame).toHaveBeenCalledTimes(1);
  await act(async () => finishFirst(makeFramePacket()));
  expect(renderFrame.mock.calls.map(([, , , snapshot]) => snapshot?.tick)).toEqual([100, 103]);
  expect(presented.mock.calls).toEqual([[100], [103]]);

  view.rerender(viewAt(103));
  expect(renderFrame).toHaveBeenCalledTimes(2);
  liveTick = 101;
  view.rerender(viewAt(101, 1));
  await waitFor(() => expect(renderFrame.mock.lastCall?.[3]?.tick).toBe(101));
  view.unmount();
  expect(callbacks.size).toBe(0);
});

it('retains the pending snapshot when native present falls back to canvas readback', async () => {
  vi.spyOn(console, 'warn').mockImplementation(() => undefined);
  const presentFrame = vi.fn<NonNullable<NativeScene3DApi['presentFrame']>>().mockImplementation(
    async (_id, _width, _height, snapshot) => {
      if (snapshot?.tick === 110) throw Error('surface lost');
    },
  );
  const renderFrame = vi.fn<NativeScene3DApi['renderFrame']>().mockResolvedValue(makeFramePacket());
  setNativeScene3DApiForTests({ ...makeMockApi(), presentFrame, renderFrame, syncSurface: vi.fn().mockResolvedValue(true) });
  const presented = vi.fn();
  const view = renderInteractive(<Scene3DView {...replayProps} tick={100} onFramePresented={presented} />);
  await waitFor(() => expect(presentFrame).toHaveBeenCalled());
  view.rerender(<Scene3DView {...replayProps} tick={110} onFramePresented={presented} />);
  await waitFor(() => expect(renderFrame.mock.lastCall?.[3]?.tick).toBe(110));
  expect(presentFrame.mock.calls.some(([, , , snapshot]) => snapshot?.tick === 110)).toBe(true);
  expect(presented.mock.calls.filter(([tick]) => tick === 110)).toHaveLength(1);
});
