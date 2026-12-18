import { act, waitFor } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';

import { renderInteractive } from '../../../test/render';
import { setNativeScene3DApiForTests, type NativeScene3DApi } from '../nativeScene3d';
import { Scene3DView } from '../Scene3DView';
import { makeFramePacket, makeMockApi, sampleFrames, setupScene3DCanvasMocks } from './test/scene3dTestHarness';

const snapshotBuilder = vi.hoisted(() => vi.fn());
vi.mock(import('./buildFrameSnapshot'), async (importOriginal) => {
  const original = await importOriginal();
  return {
    ...original,
    buildFrameSnapshot: (...args) => {
      snapshotBuilder(...args);
      return original.buildFrameSnapshot(...args);
    },
  };
});

setupScene3DCanvasMocks();
afterEach(() => vi.unstubAllGlobals());

const replayProps = {
  mapName: 'de_inferno', frames: sampleFrames, bulletTraces: [], heDetonations: [], tickRate: 64, selectedPlayerId: null,
};

it('loads native ARPL once and sends playback controls without a snapshot pump', async () => {
  const loadReplay = vi.fn<NonNullable<NativeScene3DApi['loadReplay']>>()
    .mockResolvedValue({ startTick: 100, endTick: 500, tickRate: 64, frameCount: 200 });
  const setReplayControl = vi.fn<NonNullable<NativeScene3DApi['setReplayControl']>>().mockResolvedValue(null);
  const unloadReplay = vi.fn<NonNullable<NativeScene3DApi['unloadReplay']>>().mockResolvedValue(undefined);
  const presentFrame = vi.fn<NonNullable<NativeScene3DApi['presentFrame']>>().mockResolvedValue(undefined);
  const renderFrame = vi.fn<NativeScene3DApi['renderFrame']>().mockResolvedValue(makeFramePacket());
  const syncSurface = vi.fn<NonNullable<NativeScene3DApi['syncSurface']>>().mockResolvedValue(true);
  setNativeScene3DApiForTests({ ...makeMockApi(), loadReplay, setReplayControl, unloadReplay, presentFrame, renderFrame, syncSurface });
  const rounds = [{ startTick: 100, endTick: 500 }];
  let liveTick = 100.25;
  const readTick = () => liveTick;
  const tree = (props: Partial<React.ComponentProps<typeof Scene3DView>> = {}) =>
    <Scene3DView {...replayProps} rounds={rounds} tick={100} readTick={readTick} playing
      replaySource={{ kind: 'demo', demoId: 'demo-a' }} {...props} />;
  const view = renderInteractive(tree());
  await waitFor(() => expect(setReplayControl).toHaveBeenCalledTimes(1));
  const viewportId = loadReplay.mock.calls[0]![0];
  expect(loadReplay).toHaveBeenCalledWith(viewportId, { kind: 'demo', demoId: 'demo-a' }, { rounds });
  expect(setReplayControl.mock.lastCall).toEqual([
    viewportId, { tick: 100.25, playing: true, rate: 1, seekRevision: 0, view: { mode: 'free' } },
  ]);

  liveTick = 104.75;
  view.rerender(tree({ tick: 104 }));
  view.rerender(tree({ tick: 105 }));
  expect(setReplayControl).toHaveBeenCalledTimes(1);

  view.rerender(tree({ tick: 105, playbackRate: 2 }));
  await waitFor(() => expect(setReplayControl.mock.lastCall?.[1]).toMatchObject({ tick: 104.75, rate: 2 }));
  liveTick = 201.5;
  view.rerender(tree({ tick: 201, playbackRate: 2, seekRevision: 1, mode: 'follow', selectedPlayerId: 'p1', showBomb: false }));
  await waitFor(() => expect(setReplayControl.mock.lastCall?.[1]).toMatchObject({
    tick: 201.5, seekRevision: 1, view: { mode: 'follow', selectedPlayerId: 'p1', layers: 3 },
  }));
  expect(JSON.stringify(setReplayControl.mock.lastCall?.[1]).length).toBeLessThan(200);

  view.rerender(tree({ tick: 202.5, playing: false, seekRevision: 1 }));
  await waitFor(() => expect(setReplayControl.mock.lastCall?.[1]).toMatchObject({ tick: 202.5, playing: false }));
  expect(loadReplay).toHaveBeenCalledTimes(1);
  expect(snapshotBuilder).not.toHaveBeenCalled();
  expect(presentFrame).not.toHaveBeenCalled();
  expect(renderFrame).not.toHaveBeenCalled();
  view.unmount();
  expect(unloadReplay).toHaveBeenCalledExactlyOnceWith(viewportId);
});

it('prewarms a hidden camera viewport with one snapshot-free readback before attaching', async () => {
  const loadReplay = vi.fn<NonNullable<NativeScene3DApi['loadReplay']>>()
    .mockResolvedValue({ startTick: 100, endTick: 500, tickRate: 64, frameCount: 200 });
  const setReplayControl = vi.fn<NonNullable<NativeScene3DApi['setReplayControl']>>().mockResolvedValue(null);
  const renderFrame = vi.fn<NativeScene3DApi['renderFrame']>().mockResolvedValue(makeFramePacket());
  const presented = vi.fn();
  setNativeScene3DApiForTests({
    ...makeMockApi(), loadReplay, setReplayControl, renderFrame,
    unloadReplay: vi.fn().mockResolvedValue(undefined),
    syncSurface: vi.fn().mockResolvedValue(true),
  });
  const camera = (visible: boolean) => <Scene3DView {...replayProps} tick={105.5}
    replaySource={{ kind: 'run', runId: 'producer-a' }} onFramePresented={presented}
    playing playbackRate={1.5} presented={visible} />;
  const view = renderInteractive(camera(false));
  await waitFor(() => expect(presented).toHaveBeenCalledExactlyOnceWith(105.5));
  expect(setReplayControl.mock.lastCall?.[1]).toMatchObject({ playing: false, rate: 1.5 });
  expect(renderFrame.mock.calls).toEqual([[loadReplay.mock.calls[0]![0], 800, 600]]);

  view.rerender(camera(true));
  await waitFor(() => expect(setReplayControl.mock.lastCall?.[1]).toMatchObject({ playing: true, rate: 1.5 }));
  expect(loadReplay).toHaveBeenCalledTimes(1);
  expect(renderFrame).toHaveBeenCalledTimes(1);
  expect(snapshotBuilder).not.toHaveBeenCalled();
});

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

it('overlaps native match loading with map preparation and waits for both before displaying the shot', async () => {
  let register!: () => void;
  let mapReady!: (duration: number) => void;
  const registered = new Promise<void>((resolve) => { register = resolve; });
  const map = new Promise<number>((resolve) => { mapReady = resolve; });
  const api = {
    ...makeMockApi(),
    createViewport: vi.fn().mockReturnValue(registered),
    loadMap: vi.fn().mockReturnValue(map),
    loadReplay: vi.fn().mockResolvedValue({ startTick: 100, endTick: 500, tickRate: 64, frameCount: 200 }),
    setReplayControl: vi.fn().mockResolvedValue(null),
    unloadReplay: vi.fn().mockResolvedValue(undefined),
  };
  setNativeScene3DApiForTests(api);
  renderInteractive(<Scene3DView mapName="de_inferno" selectedPlayerId="target" initialMode="camera"
    tick={102.375} tickRate={64} replaySource={{ kind: 'run', runId: 'exact-run' }} />);
  await waitFor(() => expect(api.loadMap).toHaveBeenCalled());
  expect(api.loadReplay).not.toHaveBeenCalled();
  await act(async () => register());
  await waitFor(() => expect(api.loadReplay).toHaveBeenCalledWith(expect.any(String), { kind: 'run', runId: 'exact-run' }, {}));
  expect(api.setReplayControl).not.toHaveBeenCalled();
  await act(async () => mapReady(30));
  await waitFor(() => expect(api.setReplayControl.mock.lastCall?.[1].tick).toBe(102.375));
  expect(api.loadReplay).toHaveBeenCalledTimes(1);
  expect(snapshotBuilder).not.toHaveBeenCalled();
});

it('reports a native producer load failure, retains the slot and retries it on demand', async () => {
  const api = {
    ...makeMockApi(),
    loadReplay: vi.fn().mockRejectedValueOnce(new Error('Missing producer'))
      .mockResolvedValue({ startTick: 100, endTick: 500, tickRate: 64, frameCount: 200 }),
    setReplayControl: vi.fn().mockResolvedValue(null),
    unloadReplay: vi.fn().mockResolvedValue(undefined),
  };
  setNativeScene3DApiForTests(api);
  const view = renderInteractive(<Scene3DView mapName="de_inferno" selectedPlayerId="target" initialMode="camera"
    tick={105} tickRate={64} replaySource={{ kind: 'run', runId: 'exact-run' }} />);
  expect((await view.findByRole('alert')).textContent).toContain('Missing producer');
  expect(api.setReplayControl).not.toHaveBeenCalled();
  act(() => view.getByRole('button', { name: '重试' }).click());
  await waitFor(() => expect(api.setReplayControl.mock.lastCall?.[1].tick).toBe(105));
  expect(api.loadReplay).toHaveBeenCalledTimes(2);
  expect(api.loadReplay.mock.calls[1]![0]).toEqual(api.loadReplay.mock.calls[0]![0]);
  expect(view.queryByRole('alert')).toBeNull();
});
