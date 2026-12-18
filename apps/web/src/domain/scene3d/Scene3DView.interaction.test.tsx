import { fireEvent, screen, waitFor } from '@testing-library/react';
import { useState } from 'react';
import { describe, expect, it, vi } from 'vitest';

import { renderInteractive } from '../../test/render';
import { getNativeScene3DApi, setNativeScene3DApiForTests } from './nativeScene3d';
import { Scene3DView } from './Scene3DView';
import {
  makeFramePacket,
  makeMockApi,
  sampleFrames,
  setupScene3DCanvasMocks,
} from './scene3dView/test/scene3dTestHarness';

const { putImageDataSpy } = setupScene3DCanvasMocks();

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
    await waitFor(() =>
      expect(api.renderFrame).toHaveBeenCalledWith(viewportId, 800, 600, expect.anything()),
    );
    await waitFor(() => expect(putImageDataSpy).toHaveBeenCalled());
    await waitFor(() => expect(onPresented).toHaveBeenCalledWith(100));

    expect(screen.getByText(/Vulkan · NVIDIA GeForce RTX 5060 Ti/u)).toBeTruthy();

    unmount();
    await waitFor(() => expect(api.destroyViewport).toHaveBeenCalledWith(viewportId));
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
    let models: { onmessage: () => void } | undefined;
    const invoke = vi.fn((cmd: string, params?: { onModelsReady?: { onmessage: () => void } }) => {
      if (cmd === 'scene3d_create_viewport') models = params?.onModelsReady;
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
    const win = window as unknown as { __TAURI_INTERNALS__?: { invoke: typeof invoke, transformCallback: () => number } };
    win.__TAURI_INTERNALS__ = { invoke, transformCallback: () => 1 };
    try {
      expect(getNativeScene3DApi().available).toBe(false);
      vi.stubGlobal('isTauri', true);
      expect(getNativeScene3DApi().available).toBe(true);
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
      expect(models).toBeDefined();
      models!.onmessage();
      await waitFor(() => expect(invoke.mock.calls.filter(([cmd]) => cmd === 'scene3d_render_frame')).toHaveLength(renderCalls.length + 1));
      expect(invoke.mock.calls.filter(([cmd]) => cmd === 'scene3d_load_map')).toHaveLength(1);
    } finally {
      delete win.__TAURI_INTERNALS__;
      vi.unstubAllGlobals();
    }
  });
});
