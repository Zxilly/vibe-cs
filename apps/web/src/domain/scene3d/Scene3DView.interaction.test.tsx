import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { QueryClientProvider } from '@tanstack/react-query';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { DesktopClientProvider, type DesktopClient } from '../../data/desktopClient';
import { qk } from '../../data/keys';
import { createTestQueryClient } from '../../data/test/renderDataHook';
import { mockMapScene } from '../../dev/mockMapScene';
import type { ReplayFrameRecord } from '../../shared/desktop/dto';
import { renderInteractive } from '../../test/render';
import { Scene3DView } from './Scene3DView';

const renderer = vi.hoisted(() => ({ create: vi.fn(), setState: vi.fn(), setMap: vi.fn(), resetView: vi.fn(), dispose: vi.fn() }));
vi.mock('./Scene3DRenderer', () => ({ Scene3DRenderer: class {
  constructor(_canvas: HTMLCanvasElement, _select: unknown, _lost: unknown, presented: (tick: number) => void) { renderer.create(presented); }
  setState = renderer.setState;
  setPresentationHeld() {}
  setMap = renderer.setMap;
  resetView = renderer.resetView;
  dispose = renderer.dispose;
} }));

const FRAMES: ReplayFrameRecord[] = [{ tick: 100, projectiles: [], bomb: null, players: [{
  id: 'player', name: 'Player', team: 'A', position: [0, 0, 0], yaw: 0, pitch: 0,
  health: 100, armor: 100, alive: true, weapon: 'ak47', input: null,
}] }];

beforeEach(() => vi.resetAllMocks());
afterEach(cleanup);

function tree(tick = 100, cameraAspectRatio: number | null = null) {
  return <DesktopClientProvider client={{ getMapSceneBinary: vi.fn().mockRejectedValue(new Error('CS2 unavailable')) } as unknown as DesktopClient}>
    <Scene3DView mapName="de_mirage" frames={FRAMES} tick={tick} tickRate={64} selectedPlayerId="player" cameraAspectRatio={cameraAspectRatio} />
  </DesktopClientProvider>;
}

it('keeps the same renderer when time changes and releases it on unmount', async () => {
  const view = renderInteractive(tree());
  await waitFor(() => expect(renderer.create).toHaveBeenCalledTimes(1));
  view.rerender(tree(101));
  await waitFor(() => expect(renderer.setState).toHaveBeenLastCalledWith(expect.objectContaining({ tick: 101 })));
  expect(renderer.create).toHaveBeenCalledTimes(1);
  view.unmount();
  expect(renderer.dispose).toHaveBeenCalledTimes(1);
});

it('updates the recording aperture without replacing the renderer or resetting its transport', async () => {
  const view = renderInteractive(tree(101, 16 / 9));
  await waitFor(() => expect(renderer.setState).toHaveBeenLastCalledWith(expect.objectContaining({ tick: 101, cameraAspectRatio: 16 / 9 })));
  view.rerender(tree(102, 4 / 3));
  await waitFor(() => expect(renderer.setState).toHaveBeenLastCalledWith(expect.objectContaining({ tick: 102, cameraAspectRatio: 4 / 3 })));
  expect(renderer.create).toHaveBeenCalledTimes(1);
});

it('reports a presented frame only from the renderer and ignores callbacks after disposal', async () => {
  const presented = vi.fn();
  const view = renderInteractive(<DesktopClientProvider client={{ getMapSceneBinary: vi.fn().mockRejectedValue(new Error('no map')) } as unknown as DesktopClient}>
    <Scene3DView mapName="de_mirage" frames={FRAMES} tick={100} tickRate={64} selectedPlayerId="player" onFramePresented={presented} />
  </DesktopClientProvider>);
  await screen.findByText('地图暂不可用，当前仅显示选手与镜头。');
  await waitFor(() => expect(renderer.create).toHaveBeenCalledTimes(1));
  expect(presented).not.toHaveBeenCalled();
  const rendered = renderer.create.mock.calls[0]![0] as (tick: number) => void;
  rendered(100);
  expect(presented).toHaveBeenCalledWith(100);
  view.unmount();
  rendered(101);
  expect(presented).toHaveBeenCalledTimes(1);
});

it('says the map is unavailable when the GPU cannot draw it, without offering a retry', async () => {
  renderer.setMap.mockImplementation((map: unknown) => map === null);
  renderInteractive(<DesktopClientProvider client={{ getMapSceneBinary: vi.fn().mockResolvedValue(mockMapScene()) } as unknown as DesktopClient}>
    <Scene3DView mapName="de_mirage" frames={FRAMES} tick={100} tickRate={64} selectedPlayerId="player" />
  </DesktopClientProvider>);
  await screen.findByText('地图暂不可用，当前仅显示选手与镜头。');
  expect(screen.queryByRole('button', { name: '重试' })).toBeNull();
});

it('does not report frames drawn before the map scene arrived', async () => {
  let deliver!: (bytes: ArrayBuffer) => void;
  const getMapSceneBinary = vi.fn(() => new Promise<ArrayBuffer>((resolve) => { deliver = resolve; }));
  const presented = vi.fn();
  renderInteractive(<DesktopClientProvider client={{ getMapSceneBinary } as unknown as DesktopClient}>
    <Scene3DView mapName="de_mirage" frames={FRAMES} tick={100} tickRate={64} selectedPlayerId="player" onFramePresented={presented} />
  </DesktopClientProvider>);
  await waitFor(() => expect(renderer.create).toHaveBeenCalledTimes(1));
  const rendered = renderer.create.mock.calls[0]![0] as (tick: number) => void;
  // The renderer already draws players; a preview pool slot must not show that.
  rendered(100);
  expect(presented).not.toHaveBeenCalled();

  await act(async () => deliver(mockMapScene()));
  await waitFor(() => expect(renderer.setMap).toHaveBeenLastCalledWith(expect.objectContaining({ batches: expect.any(Array) })));
  rendered(100);
  expect(presented).toHaveBeenCalledExactlyOnceWith(100);
});

it('says that the map is loading where no status bar does, until it arrives', async () => {
  let deliver!: (bytes: ArrayBuffer) => void;
  const getMapSceneBinary = vi.fn(() => new Promise<ArrayBuffer>((resolve) => { deliver = resolve; }));
  // A preview pool slot that is the transport target but has no frame yet.
  renderInteractive(<DesktopClientProvider client={{ getMapSceneBinary } as unknown as DesktopClient}>
    <Scene3DView mapName="de_mirage" frames={FRAMES} tick={100} tickRate={64} selectedPlayerId="player" showControls={false} presented={false} active />
  </DesktopClientProvider>);
  expect((await screen.findByText('正在加载地图…')).closest('[role="status"]')).toBeTruthy();
  await act(async () => deliver(mockMapScene()));
  await waitFor(() => expect(screen.queryByText('正在加载地图…')).toBeNull());
});

it('retains the 3D player scene when the map is unavailable', async () => {
  renderInteractive(tree());
  expect(await screen.findByText('地图暂不可用，当前仅显示选手与镜头。')).toBeTruthy();
  expect(screen.getByRole('application')).toBeTruthy();
  expect(renderer.setMap).toHaveBeenCalledWith(null);
  expect(renderer.setState).toHaveBeenCalledWith(expect.objectContaining({ frames: FRAMES }));
});

it('retries a failed graphics context with a new canvas rather than reusing the lost context', async () => {
  renderer.create.mockImplementationOnce(() => { throw new Error('WebGL2 unavailable'); });
  renderInteractive(tree());
  expect(await screen.findByRole('alert')).toBeTruthy();
  const failedCanvas = screen.getByRole('application');
  fireEvent.click(screen.getByRole('button', { name: '重新加载 3D' }));
  await waitFor(() => expect(renderer.create).toHaveBeenCalledTimes(2));
  expect(screen.getByRole('application')).not.toBe(failedCanvas);
  expect(screen.queryByRole('alert')).toBeNull();
});

it('removes an old cached map when refreshing it fails', async () => {
  const client = createTestQueryClient();
  const map = { origin: [0, 0, 0], step: [1, 1, 1], textures: [], materials: [], batches: [] };
  client.setQueryData(qk.maps.scene('de_mirage'), map);
  renderInteractive(<QueryClientProvider client={client}>{tree()}</QueryClientProvider>);
  await waitFor(() => expect(renderer.setMap).toHaveBeenLastCalledWith(map));
  await act(() => client.invalidateQueries({ queryKey: qk.maps.scene('de_mirage') }));
  expect(await screen.findByText('地图暂不可用，当前仅显示选手与镜头。')).toBeTruthy();
  expect(renderer.setMap).toHaveBeenLastCalledWith(null);
  expect(screen.getByRole('application')).toBeTruthy();
});
