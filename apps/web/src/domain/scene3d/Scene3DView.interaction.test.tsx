import { cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { useState } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import type { CameraPoseDiagnostic, CameraSample, ReplayFrameRecord } from '../../shared/desktop/dto';
import { renderInteractive } from '../../test/render';
import {
  getNativeScene3DApi,
  setNativeScene3DApiForTests,
  type NativeScene3DApi,
} from './nativeScene3d';
import { Scene3DView } from './Scene3DView';

function makeFramePacket(width = 4, height = 4): ArrayBuffer {
  const buf = new ArrayBuffer(8 + width * height * 4);
  const header = new Uint32Array(buf, 0, 2);
  header[0] = width;
  header[1] = height;
  const pixels = new Uint8Array(buf, 8);
  pixels.fill(200);
  return buf;
}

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
    createViewport: vi.fn().mockResolvedValue(undefined),
    destroyViewport: vi.fn().mockResolvedValue(undefined),
    renderFrame: vi.fn().mockImplementation(() => Promise.resolve(makeFramePacket(4, 4))),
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

const putImageDataSpy = vi.fn();

beforeEach(() => {
  vi.clearAllMocks();
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue({
    x: 0,
    y: 0,
    left: 0,
    top: 0,
    right: 800,
    bottom: 600,
    width: 800,
    height: 600,
    toJSON: () => ({}),
  });
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue({
    putImageData: putImageDataSpy,
  } as unknown as CanvasRenderingContext2D);
  if (typeof globalThis.ImageData === 'undefined') {
    vi.stubGlobal(
      'ImageData',
      class MockImageData {
        readonly data: Uint8ClampedArray;
        readonly width: number;
        readonly height: number;
        constructor(data: Uint8ClampedArray, width: number, height: number) {
          this.data = data;
          this.width = width;
          this.height = height;
        }
      },
    );
  }
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  cleanup();
  setNativeScene3DApiForTests(null);
});

describe('Scene3DView (native Rust offscreen Vulkan canvas)', () => {
  it('registers a viewport session, loads the map, paints frames, and destroys only its viewport on unmount', async () => {
    const api = makeMockApi();
    setNativeScene3DApiForTests(api);
    const onReady = vi.fn();
    const onPresented = vi.fn();

    const { unmount } = renderInteractive(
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

    expect(api.createViewport).toHaveBeenCalledTimes(1);
    const viewportId = (api.createViewport as ReturnType<typeof vi.fn>).mock.calls[0]![0] as string;
    expect(api.loadMap).toHaveBeenCalledWith('de_inferno');
    await waitFor(() => expect(onReady).toHaveBeenCalledWith(true));
    await waitFor(() => expect(api.setFrame).toHaveBeenCalledWith(viewportId, expect.anything()));
    await waitFor(() => expect(api.renderFrame).toHaveBeenCalledWith(viewportId, 800, 600));
    await waitFor(() => expect(putImageDataSpy).toHaveBeenCalled());
    await waitFor(() => expect(onPresented).toHaveBeenCalledWith(100));

    expect(screen.getByText(/Vulkan · NVIDIA GeForce RTX 5060 Ti/u)).toBeTruthy();

    unmount();
    expect(api.destroyViewport).toHaveBeenCalledWith(viewportId);
    expect(api.unloadMap).not.toHaveBeenCalled();
  });

  it('pre-warms hidden active slots (active=true, presented=false) and fires onFramePresented only after paint', async () => {
    let resolveRender!: (buf: ArrayBuffer) => void;
    const renderFrame = vi.fn(
      () => new Promise<ArrayBuffer>((resolve) => {
        resolveRender = resolve;
      }),
    );
    const api = { ...makeMockApi(), renderFrame };
    setNativeScene3DApiForTests(api);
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
        active
        presented={false}
        showControls={false}
        frameStyle={{ transform: 'scale(0.95)' }}
        onFramePresented={onPresented}
      />,
    );

    await waitFor(() => expect(renderFrame).toHaveBeenCalled());
    expect(onPresented).not.toHaveBeenCalled();

    resolveRender(makeFramePacket(4, 4));
    await waitFor(() => expect(putImageDataSpy).toHaveBeenCalled());
    await waitFor(() => expect(onPresented).toHaveBeenCalledWith(100));

    // frameStyle must be applied to <canvas>, not the outer container.
    const root = document.querySelector<HTMLElement>('[data-scene3d-root]');
    const canvas = document.querySelector<HTMLCanvasElement>('[data-scene3d-canvas]');
    expect(root?.style.transform).toBe('');
    expect(canvas?.style.transform).toBe('scale(0.95)');
  });

  it('scopes keyboard pan/WASD to the focused viewport div and routes wheel/mode controls', async () => {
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

    const viewportId = (api.createViewport as ReturnType<typeof vi.fn>).mock.calls[0]![0] as string;
    const viewport = screen.getByRole('application', { name: '3D 原生地图视图' });

    // Window keydown outside viewport must not steal timeline shortcuts or move camera.
    fireEvent.keyDown(window, { code: 'KeyS', key: 's' });
    expect(api.cameraInput).not.toHaveBeenCalled();

    // Arrow key pan on focused viewport div routes to cameraInput.
    viewport.focus();
    fireEvent.keyDown(viewport, { key: 'ArrowLeft' });
    expect(api.cameraInput).toHaveBeenCalledWith(viewportId, { kind: 'pan', dx: 48, dy: 0 });

    fireEvent.wheel(viewport, { deltaY: 120 });
    expect(api.cameraInput).toHaveBeenCalledWith(viewportId, { kind: 'zoom', delta: 120 });

    const modeSelect = screen.getByLabelText<HTMLSelectElement>('3D 视角');
    fireEvent.change(modeSelect, { target: { value: 'follow' } });
    expect(api.cameraInput).toHaveBeenCalledWith(viewportId, { kind: 'setMode', mode: 'follow' });
  });

  it('passes camera quaternions, diagnostic path, and interpolated dynamic prop metadata to Rust', async () => {
    const api = makeMockApi();
    setNativeScene3DApiForTests(api);

    const samples: readonly CameraSample[] = [
      { timeSeconds: 0, tick: 90, position: { x: 0, y: 0, z: 64 }, quaternion: [0, 0, 0, 1], fov: 90 },
      { timeSeconds: 0.3125, tick: 110, position: { x: 100, y: 0, z: 64 }, quaternion: [0, 0, 0, 1], fov: 90 },
    ];
    const diagnostics: readonly CameraPoseDiagnostic[] = [
      {
        timeSeconds: 0,
        tick: 90,
        wallDistance: 64,
        insideSolid: false,
        nearWall: false,
        crossedSurface: false,
        headOccluded: false,
        chestOccluded: false,
        targetInView: true,
      },
      {
        timeSeconds: 0.3125,
        tick: 110,
        wallDistance: 0,
        insideSolid: true,
        nearWall: false,
        crossedSurface: false,
        headOccluded: false,
        chestOccluded: false,
        targetInView: true,
      },
    ];

    renderInteractive(
      <Scene3DView
        mapName="de_inferno"
        frames={sampleFrames}
        bulletTraces={[]}
        heDetonations={[]}
        dynamicProps={[
          {
            id: 7,
            kind: 'rotating_door',
            spawn_origin: [10, 20, 30],
            spawn_angles: [0, 0, 0],
            name: 'door_a',
            states: [
              { tick: 90, intact: true, angles: [0, 0, 0], interpolate: false },
              { tick: 110, intact: true, angles: [0, 90, 0], interpolate: true },
            ],
          },
        ]}
        cameraSamples={samples}
        cameraDiagnostics={diagnostics}
        cameraAspectRatio={16 / 9}
        tick={100}
        tickRate={64}
        selectedPlayerId="p1"
      />,
    );

    await waitFor(() => expect(api.setFrame).toHaveBeenCalled());
    const [, snapshot] = (api.setFrame as ReturnType<typeof vi.fn>).mock.lastCall!;
    expect(snapshot.cameraPose?.quaternion).toEqual([0, 0, 0, 1]);
    expect(snapshot.cameraPath).toHaveLength(2);
    expect(snapshot.cameraPath[1].hasIssue).toBe(true);
    expect(snapshot.dynamicProps[0]).toMatchObject({
      entityIndex: 7,
      kind: 'rotating_door',
      spawnOrigin: [10, 20, 30],
      name: 'door_a',
      visible: true,
      angles: [0, 45, 0],
    });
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

  it('returns a stable Tauri API singleton and never loops loadMap or ready state on parent re-renders', async () => {
    const invoke = vi.fn((cmd: string) => {
      if (cmd === 'scene3d_load_map') return Promise.resolve(120);
      if (cmd === 'scene3d_render_frame') return Promise.resolve(makeFramePacket(4, 4));
      if (cmd === 'scene3d_info') {
        return Promise.resolve({
          adapterName: 'RTX 5060 Ti',
          backend: 'Vulkan',
          hasPipelineCache: true,
          pipelineCompileMs: 15,
          loadedMap: 'de_inferno',
          mapUploadMs: 120,
        });
      }
      return Promise.resolve(undefined);
    });
    const win = window as unknown as { __TAURI_INTERNALS__?: { invoke: typeof invoke } };
    win.__TAURI_INTERNALS__ = { invoke };
    try {
      expect(getNativeScene3DApi()).toBe(getNativeScene3DApi());

      const readyChanges: boolean[] = [];
      function ParentHarness() {
        const [ready, setReady] = useState(false);
        return (
          <>
            <button type="button" disabled={!ready}>复位视角</button>
            <Scene3DView
              mapName="de_inferno"
              frames={sampleFrames}
              bulletTraces={[]}
              heDetonations={[]}
              tick={100}
              tickRate={64}
              selectedPlayerId="p1"
              onRendererReadyChange={(next) => {
                readyChanges.push(next);
                setReady(next);
              }}
            />
          </>
        );
      }

      renderInteractive(<ParentHarness />);
      await waitFor(() => expect(screen.getAllByRole<HTMLButtonElement>('button', { name: '复位视角' })[0]!.disabled).toBe(false));
      const loadCalls = invoke.mock.calls.filter(([cmd]) => cmd === 'scene3d_load_map');
      expect(loadCalls).toHaveLength(1);
      expect(readyChanges).toEqual([false, true]);
      const renderCalls = invoke.mock.calls.filter(([cmd]) => cmd === 'scene3d_render_frame');
      expect(renderCalls.length).toBeGreaterThanOrEqual(1);
    } finally {
      delete win.__TAURI_INTERNALS__;
    }
  });
});
