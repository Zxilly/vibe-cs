import { cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import type { ReplayFrameRecord } from '../../shared/desktop/dto';
import { renderInteractive } from '../../test/render';
import { setNativeScene3DApiForTests, type NativeScene3DApi } from './nativeScene3d';
import { Scene3DView } from './Scene3DView';

function makeMockApi() {
  const api: NativeScene3DApi = {
    available: true,
    info: vi.fn().mockResolvedValue({
      adapterName: 'NVIDIA GeForce RTX 5060 Ti',
      backend: 'Vulkan',
      hasPipelineCache: true,
      pipelineCompileMs: 66.8,
      loadedMap: 'de_inferno',
      mapUploadMs: 358.6,
    }),
    setViewport: vi.fn().mockResolvedValue(undefined),
    loadMap: vi.fn().mockResolvedValue(358.6),
    unloadMap: vi.fn().mockResolvedValue(undefined),
    setFrame: vi.fn().mockResolvedValue(undefined),
    cameraInput: vi.fn().mockResolvedValue(undefined),
    setQuality: vi.fn().mockResolvedValue(undefined),
    pickPlayer: vi.fn().mockResolvedValue('p1'),
  };
  return api;
}

const sampleFrames: readonly ReplayFrameRecord[] = [
  {
    tick: 100,
    players: [
      {
        id: 'p1',
        name: 'Alpha',
        team: 'A',
        side: 'CT',
        position: [100, 200, 10],
        yaw: 90,
        pitch: 0,
        health: 100,
        armor: 100,
        alive: true,
        weapon: 'weapon_ak47',
        input: null,
        character: null,
        duck: 0,
        weapon_item: null,
        weapon_paint: null,
      },
    ],
    projectiles: [],
    bomb: null,
  },
];

beforeEach(() => {
  vi.clearAllMocks();
});

afterEach(() => {
  cleanup();
  setNativeScene3DApiForTests(null);
  delete document.documentElement.dataset.native3dActive;
});

describe('Scene3DView (native Rust wgpu viewport)', () => {
  it('enables transparent punch-through, loads the map natively in Rust, and submits frame snapshots', async () => {
    const api = makeMockApi();
    setNativeScene3DApiForTests(api);
    const onReady = vi.fn();
    const onPresented = vi.fn();

    renderInteractive(
      <Scene3DView
        mapName="de_inferno"
        frames={sampleFrames}
        bulletTraces={[]}
        heDetonations={[]}
        tick={100}
        tickRate={64}
        selectedPlayerId="p1"
        onRendererReadyChange={onReady}
        onFramePresented={onPresented}
      />,
    );

    expect(document.documentElement.dataset.native3dActive).toBe('true');
    expect(api.loadMap).toHaveBeenCalledWith('de_inferno');
    expect(api.setViewport).toHaveBeenCalled();

    await waitFor(() => expect(onReady).toHaveBeenCalledWith(true));
    await waitFor(() => expect(api.setFrame).toHaveBeenCalled());
    await waitFor(() => expect(onPresented).toHaveBeenCalledWith(100));

    expect(screen.getByText(/Vulkan · NVIDIA GeForce RTX 5060 Ti/u)).toBeTruthy();
  });

  it('routes wheel zoom and mode changes to the native camera host', async () => {
    const api = makeMockApi();
    setNativeScene3DApiForTests(api);

    renderInteractive(
      <Scene3DView
        mapName="de_inferno"
        frames={sampleFrames}
        bulletTraces={[]}
        heDetonations={[]}
        tick={100}
        tickRate={64}
        selectedPlayerId="p1"
      />,
    );

    const viewport = screen.getByRole('application', { name: '3D 原生地图视图' });
    fireEvent.wheel(viewport, { deltaY: 120 });
    expect(api.cameraInput).toHaveBeenCalledWith({ kind: 'zoom', delta: 120 });

    const modeSelect = screen.getByLabelText<HTMLSelectElement>('3D 视角模式');
    fireEvent.change(modeSelect, { target: { value: 'follow' } });
    expect(api.cameraInput).toHaveBeenCalledWith({ kind: 'setMode', mode: 'follow' });
  });

  it('shows a clear fallback notice when running outside the desktop shell', () => {
    setNativeScene3DApiForTests({
      ...makeMockApi(),
      available: false,
    });

    renderInteractive(
      <Scene3DView
        mapName="de_inferno"
        frames={sampleFrames}
        bulletTraces={[]}
        heDetonations={[]}
        tick={100}
        tickRate={64}
        selectedPlayerId="p1"
      />,
    );

    expect(screen.getByText(/原生 3D 视图需要在 Vibe CS 桌面端/u)).toBeTruthy();
    expect(document.documentElement.dataset.native3dActive).toBeUndefined();
  });

  it('surfaces map load errors with a working retry button', async () => {
    const loadMap = vi.fn().mockRejectedValueOnce(new Error('VPK not found')).mockResolvedValueOnce(120);
    setNativeScene3DApiForTests({ ...makeMockApi(), loadMap });

    renderInteractive(
      <Scene3DView
        mapName="de_inferno"
        frames={sampleFrames}
        bulletTraces={[]}
        heDetonations={[]}
        tick={100}
        tickRate={64}
        selectedPlayerId="p1"
      />,
    );

    await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('VPK not found'));
    fireEvent.click(screen.getByRole('button', { name: '重试' }));
    await waitFor(() => expect(loadMap).toHaveBeenCalledTimes(2));
  });
});
