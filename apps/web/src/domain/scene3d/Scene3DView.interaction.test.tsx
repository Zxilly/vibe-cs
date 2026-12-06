import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { QueryClientProvider } from '@tanstack/react-query';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { DesktopClientProvider, type DesktopClient } from '../../data/desktopClient';
import { qk } from '../../data/keys';
import { createTestQueryClient } from '../../data/test/renderDataHook';
import { mockMapScene } from '../../dev/mockMapScene';
import { mockAgentModel, mockPlayerKit, mockUtilitySprites, mockWeaponModel } from '../../dev/mockPlayerAssets';
import type { ReplayFrameRecord } from '../../shared/desktop/dto';
import { fixedSmoke } from '../../test/fixtures/smokeField';
import { renderInteractive } from '../../test/render';
import { Scene3DView } from './Scene3DView';

const renderer = vi.hoisted(() => ({ create: vi.fn(), init: vi.fn(() => Promise.resolve()), setQuality: vi.fn(), setState: vi.fn(), setMap: vi.fn(), setLightProbes: vi.fn(), setPlayerModels: vi.fn(), setUtilitySprites: vi.fn(), setPresentationHeld: vi.fn(), resetView: vi.fn(), dispose: vi.fn() }));
vi.mock('./Scene3DRenderer', () => ({ Scene3DRenderer: class {
  constructor(_canvas: HTMLCanvasElement, _select: unknown, _lost: unknown, presented: (tick: number) => void) { renderer.create(presented); }
  init = renderer.init;
  setQuality = renderer.setQuality;
  setState = renderer.setState;
  setPresentationHeld = renderer.setPresentationHeld;
  setMap = renderer.setMap;
  setLightProbes = renderer.setLightProbes;
  setPlayerModels = renderer.setPlayerModels;
  setUtilitySprites = renderer.setUtilitySprites;
  resetView = renderer.resetView;
  dispose = renderer.dispose;
} }));

const FRAMES: ReplayFrameRecord[] = [{ tick: 100, projectiles: [], bomb: null, players: [{
  id: 'player', name: 'Player', team: 'A', position: [0, 0, 0], yaw: 0, pitch: 0,
  health: 100, armor: 100, alive: true, weapon: 'ak47', input: null, side: null, character: null, duck: 0, weapon_item: null, weapon_paint: null,
}] }];

beforeEach(() => {
  vi.resetAllMocks();
  renderer.init.mockImplementation(() => Promise.resolve());
});
afterEach(cleanup);

function tree(tick = 100, cameraAspectRatio: number | null = null) {
  return <DesktopClientProvider client={{ getMapSceneBinary: vi.fn().mockRejectedValue(new Error('CS2 unavailable')) } as unknown as DesktopClient}>
    <Scene3DView heDetonations={[]} bulletTraces={[]} mapName="de_mirage" frames={FRAMES} tick={tick} tickRate={64} selectedPlayerId="player" cameraAspectRatio={cameraAspectRatio} />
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
    <Scene3DView heDetonations={[]} bulletTraces={[]} mapName="de_mirage" frames={FRAMES} tick={100} tickRate={64} selectedPlayerId="player" onFramePresented={presented} />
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
    <Scene3DView heDetonations={[]} bulletTraces={[]} mapName="de_mirage" frames={FRAMES} tick={100} tickRate={64} selectedPlayerId="player" />
  </DesktopClientProvider>);
  await screen.findByText('地图暂不可用，当前仅显示选手与镜头。');
  expect(screen.queryByRole('button', { name: '重试' })).toBeNull();
});

it('does not report frames drawn before the map scene arrived', async () => {
  let deliver!: (bytes: ArrayBuffer) => void;
  const getMapSceneBinary = vi.fn(() => new Promise<ArrayBuffer>((resolve) => { deliver = resolve; }));
  const presented = vi.fn();
  renderInteractive(<DesktopClientProvider client={{ getMapSceneBinary } as unknown as DesktopClient}>
    <Scene3DView heDetonations={[]} bulletTraces={[]} mapName="de_mirage" frames={FRAMES} tick={100} tickRate={64} selectedPlayerId="player" onFramePresented={presented} />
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
    <Scene3DView heDetonations={[]} bulletTraces={[]} mapName="de_mirage" frames={FRAMES} tick={100} tickRate={64} selectedPlayerId="player" showControls={false} presented={false} active />
  </DesktopClientProvider>);
  expect((await screen.findByText('正在加载地图…')).closest('[role="status"]')).toBeTruthy();
  await act(async () => deliver(mockMapScene()));
  await waitFor(() => expect(screen.queryByText('正在加载地图…')).toBeNull());
});

it('requests directional lighting only for volumetric smoke and presents the lit frame without rebuilding the map', async () => {
  const fixture = (file: string) => Uint8Array.from(readFileSync(resolve('../../crates/source-assets/tests/fixtures', file))).buffer;
  let deliver!: (bytes: ArrayBuffer) => void;
  const getMapLightProbesBinary = vi.fn(() => new Promise<ArrayBuffer>((done) => { deliver = done; }));
  const client = {
    getMapSceneBinary: vi.fn().mockResolvedValue(fixture('map_scene.vmsc')),
    getMapLightProbesBinary,
    getUtilitySpritesBinary: vi.fn().mockResolvedValue(mockUtilitySprites()),
  } as unknown as DesktopClient;
  const smokeFrames: ReplayFrameRecord[] = [{ tick: 100, bomb: null, players: [], projectiles: [{
    id: 'smoke', kind: 'smoke', owner_id: null, phase: 'effect', start_tick: 64, end_tick: 128,
    position: [0, 0, 0], active: true, radius: null, masks_vision: true, flames: [], smoke_field: fixedSmoke([[1, 1, 255]]),
  }] }];
  const presented = vi.fn();
  const viewFor = (showUtilities: boolean) => <DesktopClientProvider client={client}>
    <Scene3DView heDetonations={[]} bulletTraces={[]} mapName="de_mirage" frames={smokeFrames} tick={100} tickRate={64}
      selectedPlayerId={null} showUtilities={showUtilities} onFramePresented={presented} />
  </DesktopClientProvider>;
  const view = renderInteractive(viewFor(false));
  await waitFor(() => expect(renderer.setMap).toHaveBeenCalledWith(expect.objectContaining({ hasLightProbes: true })));
  expect(getMapLightProbesBinary).not.toHaveBeenCalled();
  view.rerender(viewFor(true));
  await waitFor(() => expect(getMapLightProbesBinary).toHaveBeenCalledTimes(1));
  const mapUpdates = renderer.setMap.mock.calls.length;
  const rendered = renderer.create.mock.calls[0]![0] as (tick: number) => void;
  rendered(100);
  expect(presented).not.toHaveBeenCalled();
  await act(async () => deliver(fixture('map_light_probes.vlpv')));
  await waitFor(() => expect(renderer.setLightProbes).toHaveBeenCalledWith(expect.arrayContaining([expect.objectContaining({ dimensions: expect.any(Array) })])));
  expect(renderer.setMap.mock.calls).toHaveLength(mapUpdates);
  rendered(100);
  expect(presented).toHaveBeenCalledWith(100);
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

/* ── player models ──────────────────────────────────────────────────────── */

const LOOKS: ReplayFrameRecord[] = [{ ...FRAMES[0]!, players: [
  { ...FRAMES[0]!.players[0]!, side: 'T', weapon_item: 7, weapon_paint: { kit: 724, seed: 512, wear: 0.123 } },
  { ...FRAMES[0]!.players[0]!, id: 'other', side: 'CT', character: 5100, weapon_item: null },
] }, { ...FRAMES[0]!, tick: 116, players: [{ ...FRAMES[0]!.players[0]!, side: 'CT', weapon_item: 9 }] }];

function deferred() {
  let resolve!: (bytes: ArrayBuffer) => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<ArrayBuffer>((ok, fail) => { resolve = ok; reject = fail; });
  return { promise, resolve, reject };
}

it('loads the shared particle textures when a visible replay needs them and delivers them to the current viewport', async () => {
  const load = vi.fn().mockResolvedValue(mockUtilitySprites());
  const client = { getUtilitySpritesBinary: load, getPlayerKitBinary: vi.fn().mockResolvedValue(mockPlayerKit()) } as unknown as DesktopClient;
  const fire = { id: 'fire', kind: 'inferno', phase: 'effect' as const, start_tick: 90, end_tick: 110,
    position: [0, 0, 0] as [number, number, number], owner_id: null, active: true, radius: 18, masks_vision: false, flames: [] };
  const frames = [{ ...FRAMES[0]!, players: [], projectiles: [fire] }];
  const treeWithFire = (showUtilities: boolean) => <DesktopClientProvider client={client}>
    <Scene3DView mapName={null} frames={frames} heDetonations={[]} bulletTraces={[]} tick={100} tickRate={64} selectedPlayerId={null} showUtilities={showUtilities} />
  </DesktopClientProvider>;
  const view = renderInteractive(treeWithFire(false));
  await waitFor(() => expect(renderer.create).toHaveBeenCalled());
  expect(load).not.toHaveBeenCalled();
  view.rerender(treeWithFire(true));
  await waitFor(() => expect(renderer.setUtilitySprites).toHaveBeenCalledWith(expect.objectContaining({ heFlare: expect.anything() })));
  expect(load).toHaveBeenCalledTimes(1);
});

async function heldCameraUntilAtlas() {
  const resource = deferred();
  const client = {
    getMapSceneBinary: vi.fn().mockResolvedValue(mockMapScene()),
    getUtilitySpritesBinary: vi.fn(() => resource.promise),
    getPlayerKitBinary: vi.fn().mockResolvedValue(mockPlayerKit()),
  } as unknown as DesktopClient;
  const presented = vi.fn();
  const fire = { id: 'fire', kind: 'inferno', phase: 'effect' as const, start_tick: 90, end_tick: 110,
    position: [0, 0, 0] as [number, number, number], owner_id: null, active: true, radius: 18, masks_vision: false, flames: [] };
  const frames = [{ ...FRAMES[0]!, projectiles: [fire] }];
  const tree = (active: boolean, seekRevision = 0) => <DesktopClientProvider client={client}>
    <Scene3DView mapName="de_mirage" frames={frames} heDetonations={[]} bulletTraces={[]} tick={100} tickRate={64}
      selectedPlayerId="player" initialMode="camera" showControls={false} presented={false} active={active}
      showPlayers={false} seekRevision={seekRevision} onFramePresented={presented} />
  </DesktopClientProvider>;
  const view = renderInteractive(tree(true));
  expect(await screen.findByText('正在加载道具特效…')).toBeTruthy();
  const rendered = renderer.create.mock.calls[0]![0] as (tick: number) => void;
  const revision = renderer.setState.mock.lastCall![0].seekRevision as number;
  rendered(100);
  expect(presented).not.toHaveBeenCalled();
  expect(renderer.setPresentationHeld).toHaveBeenLastCalledWith(true);
  return { resource, presented, tree, view, rendered, revision };
}

it('gates pooled camera presentation until the utility atlas has failed', async () => {
  const { resource, presented, rendered } = await heldCameraUntilAtlas();
  await act(async () => resource.reject(new Error('decode failed')));
  expect((await screen.findByRole('alert')).textContent).toContain('道具特效资源不可用');
  rendered(100);
  expect(presented).not.toHaveBeenCalled();
  expect(renderer.setPresentationHeld).toHaveBeenLastCalledWith(true);
});

it('gates pooled camera presentation until the utility atlas has loaded', async () => {
  const { resource, presented, tree, view, rendered, revision } = await heldCameraUntilAtlas();
  await act(async () => resource.resolve(mockUtilitySprites()));
  await waitFor(() => expect(renderer.setUtilitySprites).toHaveBeenLastCalledWith(expect.objectContaining({ heFlare: expect.anything() })));
  await waitFor(() => expect(renderer.setPresentationHeld).toHaveBeenLastCalledWith(false));
  const reMeter = renderer.setState.mock.lastCall![0].seekRevision as number;
  expect(reMeter).toBeGreaterThan(revision);
  rendered(100);
  expect(presented).toHaveBeenCalledExactlyOnceWith(100);
  view.rerender(tree(true, 1));
  expect(renderer.setState.mock.lastCall![0].seekRevision).toBeGreaterThan(reMeter);
  view.rerender(tree(false, 1));
  expect(renderer.setPresentationHeld).toHaveBeenLastCalledWith(true);
  rendered(100);
  expect(presented).toHaveBeenCalledTimes(1);
});

it('ends an unavailable camera pose or unsupported map with an alert', async () => {
  const client = {
    getMapSceneBinary: vi.fn().mockResolvedValue(mockMapScene()),
    getPlayerKitBinary: vi.fn().mockResolvedValue(mockPlayerKit()),
  } as unknown as DesktopClient;
  const presented = vi.fn();
  const tree = (mapName: string | null, selectedPlayerId: string | null) => <DesktopClientProvider client={client}>
    <Scene3DView mapName={mapName} frames={FRAMES} heDetonations={[]} bulletTraces={[]} tick={100} tickRate={64}
      selectedPlayerId={selectedPlayerId} initialMode="camera" showControls={false} showPlayers={false} presented={false}
      active onFramePresented={presented} />
  </DesktopClientProvider>;
  const view = renderInteractive(tree(null, 'absent'));
  expect((await screen.findByRole('alert')).textContent).toContain('当前时刻缺少选手位置');
  renderer.setMap.mockImplementation((map: unknown) => map === null);
  view.rerender(tree('de_mirage', 'player'));
  expect((await screen.findByRole('alert')).textContent).toContain('地图资源不可用');
  (renderer.create.mock.calls[0]![0] as (tick: number) => void)(100);
  expect(presented).not.toHaveBeenCalled();
});

it('loads every agent of the replay before presenting a frame, and asks for every weapon', async () => {
  const kit = deferred();
  const client = {
    getMapSceneBinary: vi.fn().mockRejectedValue(new Error('no map')),
    getPlayerKitBinary: vi.fn(() => kit.promise),
    getAgentModelBinary: vi.fn((character: number) => Promise.resolve(mockAgentModel(character))),
    getWeaponModelBinary: vi.fn((item: number, paint: unknown) => Promise.resolve(
      mockWeaponModel(item, (paint as { role?: 'firstperson' | 'thirdperson' } | null)?.role),
    )),
  };
  const presented = vi.fn();
  renderInteractive(<DesktopClientProvider client={client as unknown as DesktopClient}>
    <Scene3DView heDetonations={[]} bulletTraces={[]} mapName="de_mirage" frames={LOOKS} tick={100} tickRate={64} selectedPlayerId="player" onFramePresented={presented} />
  </DesktopClientProvider>);
  await waitFor(() => expect(renderer.create).toHaveBeenCalledTimes(1));
  // The side's default agents, the named one, and each weapon with the paint the server builds.
  await waitFor(() => expect(client.getAgentModelBinary.mock.calls.map(([character]) => character).toSorted((a, b) => a - b)).toEqual([5036, 5037, 5100]));
  expect(client.getWeaponModelBinary.mock.calls.map(([item, paint]) => [item, paint])).toEqual([
    [9, null], [7, { kit: 724, seed: 512, wear: 0.12, role: 'firstperson' }],
  ]);
  const rendered = renderer.create.mock.calls[0]![0] as (tick: number) => void;
  rendered(100);
  expect(presented).not.toHaveBeenCalled();
  // The renderer starts without models, and gets none until the kit and every agent have settled.
  expect(renderer.setPlayerModels.mock.calls).toEqual([[null]]);
  expect(screen.getByText('正在加载选手模型…').closest('[aria-busy="true"]')).toBeTruthy();

  await act(async () => kit.resolve(mockPlayerKit()));
  await waitFor(() => expect(renderer.setPlayerModels).toHaveBeenLastCalledWith(expect.objectContaining({ kit: expect.anything() })));
  const models = renderer.setPlayerModels.mock.lastCall![0] as { agents: Map<number, unknown>; weapons: Map<string, unknown> };
  expect([...models.agents.keys()]).toEqual([5036, 5037, 5100]);
  expect([...models.weapons.keys()]).toEqual(['9', 'firstperson/7:724:512:0.12']);
  rendered(100);
  expect(presented).toHaveBeenCalledExactlyOnceWith(100);
  expect(screen.queryByText('选手模型不可用，当前仅显示位置与朝向。')).toBeNull();
  expect(screen.queryByText('正在加载选手模型…')).toBeNull();
});

it('keeps the models it has while the next agents load, adds weapons as they arrive, and says when an agent failed', async () => {
  const weapon = deferred();
  const agent = deferred();
  const client = {
    getMapSceneBinary: vi.fn().mockRejectedValue(new Error('no map')),
    getPlayerKitBinary: vi.fn(() => Promise.resolve(mockPlayerKit())),
    getAgentModelBinary: vi.fn((character: number) => character === 5100 ? agent.promise : Promise.resolve(mockAgentModel(character))),
    getWeaponModelBinary: vi.fn((item: number) => (item === 7 ? Promise.resolve(mockWeaponModel()) : weapon.promise)),
  };
  const view = (frames: ReplayFrameRecord[]) => <DesktopClientProvider client={client as unknown as DesktopClient}>
    <Scene3DView heDetonations={[]} bulletTraces={[]} mapName="de_mirage" frames={frames} tick={100} tickRate={64} selectedPlayerId="player" />
  </DesktopClientProvider>;
  const first = [{ ...LOOKS[0]!, players: [LOOKS[0]!.players[0]!] }];
  const page = renderInteractive(view(first));
  type Models = { agents: Map<number, unknown>; weapons: Map<string, unknown> } | null;
  const last = () => renderer.setPlayerModels.mock.lastCall?.[0] as Models | undefined;
  // The first player's agent, then its weapon.
  await waitFor(() => expect(last()?.weapons.size).toBe(1));
  const drawn = last();
  page.rerender(view(LOOKS));
  expect(await screen.findByText('正在加载选手模型…')).toBeTruthy();
  // The players keep the models they have while an agent is still loading.
  expect(last()).toBe(drawn);
  await act(async () => agent.reject(new Error('bad agent')));
  // Every agent settled: the players are drawn while a weapon is still being built.
  await waitFor(() => expect([...last()!.agents.values()].map((agent) => agent === null)).toEqual([false, false, true]));
  const before = last()!.weapons.size;
  await act(async () => weapon.resolve(mockWeaponModel()));
  await waitFor(() => expect(last()!.weapons.size).toBe(before + 1));
  // The kit loaded, so the others are drawn; the agent that failed is not, and the page says so.
  expect(await screen.findByText('选手模型不可用，当前仅显示位置与朝向。')).toBeTruthy();
});

async function strictPovPreview() {
  const stock = deferred();
  const client = {
    getMapSceneBinary: vi.fn(async () => mockMapScene()),
    getPlayerKitBinary: vi.fn(async () => mockPlayerKit()),
    getAgentModelBinary: vi.fn<DesktopClient['getAgentModelBinary']>(async (character, _signal, appearance) =>
      mockAgentModel(character, appearance && 'role' in appearance && appearance.role === 'firstperson' ? 'firstperson' : 'thirdperson')),
    getWeaponModelBinary: vi.fn<DesktopClient['getWeaponModelBinary']>(async (item, paint) => {
      if (!paint || !('role' in paint)) return mockWeaponModel(item);
      if (paint.kit !== 0) throw new Error('economy build failed');
      return stock.promise;
    }),
  };
  const presented = vi.fn();
  const frames = [LOOKS[0]!];
  renderInteractive(<DesktopClientProvider client={client as unknown as DesktopClient}>
    <Scene3DView mapName="de_mirage" frames={frames} heDetonations={[]} bulletTraces={[]} tick={100} tickRate={64}
      selectedPlayerId="player" initialMode="camera" showControls={false} onFramePresented={presented} />
  </DesktopClientProvider>);

  await waitFor(() => expect(client.getWeaponModelBinary).toHaveBeenCalledWith(
    7, { kit: 0, seed: 0, wear: 0, role: 'firstperson' }, expect.any(AbortSignal),
  ));
  expect(await screen.findByText('正在加载第一人称模型…')).toBeTruthy();
  const rendered = renderer.create.mock.calls[0]![0] as (tick: number) => void;
  rendered(100);
  expect(presented).not.toHaveBeenCalled();
  return { stock, presented, rendered };
}

it('settles a strict POV preview after the stock request completes (available: true)', async () => {
  const { stock, presented, rendered } = await strictPovPreview();
  await act(async () => stock.resolve(mockWeaponModel(7, 'firstperson')));
  expect(await screen.findByText('武器外观加载失败，正在显示原版武器。')).toBeTruthy();
  expect(renderer.setPresentationHeld).toHaveBeenLastCalledWith(false);
  expect(renderer.setPlayerModels).toHaveBeenLastCalledWith(expect.objectContaining({
    weapons: expect.any(Map),
  }));
  const models = renderer.setPlayerModels.mock.lastCall![0];
  expect(models.weapons.get('firstperson/7:724:512:0.12')?.role).toBe('firstperson');
  rendered(100);
  expect(presented).toHaveBeenCalledExactlyOnceWith(100);
  expect(screen.queryByText('正在加载第一人称模型…')).toBeNull();
  expect(screen.getByText('economy build failed')).toBeTruthy();
});

it('settles a strict POV preview after the stock request completes (available: false)', async () => {
  const { stock, presented, rendered } = await strictPovPreview();
  await act(async () => stock.reject(new Error('stock build failed')));
  expect((await screen.findByRole('alert')).textContent).toContain('第一人称模型不可用');
  expect(screen.getByText('stock build failed')).toBeTruthy();
  rendered(100);
  expect(presented).not.toHaveBeenCalled();
  expect(screen.queryByText('正在加载第一人称模型…')).toBeNull();
  expect(screen.getByText('economy build failed')).toBeTruthy();
});

it('says that player models are unavailable when the kit fails, and still presents', async () => {
  const presented = vi.fn();
  renderInteractive(<DesktopClientProvider client={{
    getMapSceneBinary: vi.fn().mockRejectedValue(new Error('no map')),
    getPlayerKitBinary: vi.fn().mockRejectedValue(new Error('CS2 unavailable')),
    getAgentModelBinary: vi.fn().mockRejectedValue(new Error('CS2 unavailable')),
    getWeaponModelBinary: vi.fn().mockRejectedValue(new Error('CS2 unavailable')),
  } as unknown as DesktopClient}>
    <Scene3DView heDetonations={[]} bulletTraces={[]} mapName="de_mirage" frames={LOOKS} tick={100} tickRate={64} selectedPlayerId="player" onFramePresented={presented} />
  </DesktopClientProvider>);
  expect(await screen.findByText('选手模型不可用，当前仅显示位置与朝向。')).toBeTruthy();
  await waitFor(() => expect(renderer.create).toHaveBeenCalledTimes(1));
  expect(renderer.setPlayerModels).toHaveBeenLastCalledWith(null);
  (renderer.create.mock.calls[0]![0] as (tick: number) => void)(100);
  expect(presented).toHaveBeenCalledExactlyOnceWith(100);
});

it('says so over a preview without a status bar too', async () => {
  renderInteractive(<DesktopClientProvider client={{
    getMapSceneBinary: vi.fn().mockResolvedValue(mockMapScene()),
    getPlayerKitBinary: vi.fn().mockRejectedValue(new Error('CS2 unavailable')),
  } as unknown as DesktopClient}>
    <Scene3DView heDetonations={[]} bulletTraces={[]} mapName="de_mirage" frames={FRAMES} tick={100} tickRate={64} selectedPlayerId="player" showControls={false} />
  </DesktopClientProvider>);
  expect(await screen.findByText('选手模型不可用，当前仅显示位置与朝向。')).toBeTruthy();
  expect(screen.queryByText('地图暂不可用，当前仅显示选手与镜头。')).toBeNull();
});

it('disposes cleanly when unmounted while WebGPURenderer init is still pending', async () => {
  let resolveInit!: () => void;
  renderer.init.mockImplementationOnce(() => new Promise<void>((resolve) => { resolveInit = resolve; }));
  const view = renderInteractive(tree());
  await waitFor(() => expect(renderer.init).toHaveBeenCalledTimes(1));
  view.unmount();
  await act(async () => resolveInit());
  expect(renderer.dispose).toHaveBeenCalled();
  expect(renderer.setState).not.toHaveBeenCalled();
});

it('renders the quality popover in the top bar and propagates quality changes to the renderer', async () => {
  renderInteractive(tree());
  await waitFor(() => expect(renderer.setQuality).toHaveBeenCalledTimes(1));
  fireEvent.click(screen.getByRole('button', { name: '画质' }));
  const presetSelect = await screen.findByLabelText('画质预设');
  fireEvent.change(presetSelect, { target: { value: 'performance' } });
  await waitFor(() => expect(renderer.setQuality).toHaveBeenLastCalledWith(expect.objectContaining({
    fsr: 'balanced',
    msaa: 'off',
    dynamicShadows: 'sun',
  })));
});
