/*
 * `interaction` project — the playback engine of 回放与热力图.
 *
 * The one thing this file exists to prove is that the loop stops. A
 * `requestAnimationFrame` chain that outlived its component would go on calling
 * `setState` on a dead tree and — worse — would go on writing the address
 * (§4.4) after the user has walked to another view.
 *
 * jsdom does implement `requestAnimationFrame`, but on a real ~16 ms clock,
 * which would make every assertion here a race. So the two functions are
 * replaced with a queue the test drives by hand: `flush` runs whatever is
 * scheduled and advances a fake timestamp, and `pending` is how many callbacks
 * are outstanding. A cancelled handle really leaves the queue, so
 * 「pending === 0」 after unmount is a real statement about cancellation and not
 * about a spy having been called.
 */

import { act, fireEvent, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import type * as MatchData from '../../../../data/match';
import {
  useMapRadarOverview,
  useMatchAnalysis,
  useMatchHeatPoints,
  useMatchReplay,
} from '../../../../data/match';
import type { MatchContextUpdateOptions } from '../viewContract';
import type { MatchContextPatch } from '../workspaceContext';
import { ReplayView } from './ReplayView';
import { ANALYSIS, HEAT_POINTS, RADAR, REPLAY } from '../../../../test/fixtures/matchAnalysis';
import { queryResult, renderView, viewProps } from './test/renderView';

vi.mock('../../../../data/match', async (importOriginal) => {
  const actual = await importOriginal<typeof MatchData>();
  return {
    ...actual,
    useMatchAnalysis: vi.fn(),
    useMatchReplay: vi.fn(),
    useMatchHeatPoints: vi.fn(),
    useMapRadarOverview: vi.fn(),
  };
});

vi.mock('../../../../domain/scene3d/Scene3DView', () => ({
  Scene3DView: ({ tick }: { tick: number }) => <div data-testid="scene-preview" data-tick={tick} />,
}));

/* ── the hand-driven frame queue ─────────────────────────────────────────── */

interface FrameQueue {
  pending(): number;
  flush(deltaMs: number): void;
  restore(): void;
}

function stubAnimationFrame(): FrameQueue {
  const originalRequest = window.requestAnimationFrame;
  const originalCancel = window.cancelAnimationFrame;
  const queue = new Map<number, FrameRequestCallback>();
  let nextHandle = 1;
  let now = 0;

  window.requestAnimationFrame = ((callback: FrameRequestCallback) => {
    const handle = nextHandle;
    nextHandle += 1;
    queue.set(handle, callback);
    return handle;
  });

  window.cancelAnimationFrame = ((handle: number) => {
    queue.delete(handle);
  });

  return {
    pending: () => queue.size,
    flush(deltaMs: number) {
      now += deltaMs;
      const due = [...queue.entries()];
      queue.clear();
      act(() => {
        for (const [, callback] of due) callback(now);
      });
    },
    restore() {
      window.requestAnimationFrame = originalRequest;
      window.cancelAnimationFrame = originalCancel;
    },
  };
}

let frames: FrameQueue | null = null;

beforeEach(() => {
  vi.mocked(useMatchAnalysis).mockReturnValue(queryResult(ANALYSIS) as never);
  vi.mocked(useMatchReplay).mockReturnValue(queryResult(REPLAY) as never);
  vi.mocked(useMatchHeatPoints).mockReturnValue(queryResult(HEAT_POINTS) as never);
  vi.mocked(useMapRadarOverview).mockReturnValue(queryResult(RADAR) as never);
  frames = stubAnimationFrame();
});

it('keeps every returned floor available in one compact control and applies its heat filter', () => {
  vi.mocked(useMatchHeatPoints).mockReturnValue(queryResult(
    HEAT_POINTS.map((point, index) => ({ ...point, floor: index - 2 })),
  ) as never);
  renderView(<ReplayView.Body {...viewProps()} />);
  fireEvent.click(screen.getByRole('button', { name: '图层' }));
  fireEvent.click(screen.getByRole('checkbox', { name: '热力叠加' }));
  const floor = screen.getByRole<HTMLSelectElement>('combobox', { name: '楼层' });
  expect([...floor.options].map((option) => option.value)).toEqual(['all', '-2', '-1', '0', '1', '2', '3']);
  fireEvent.change(floor, { target: { value: '3' } });
  expect(floor.value).toBe('3');
  expect(floor.selectedOptions[0]?.textContent).toContain('3');
  expect(document.querySelector('[data-layer="heat"]')?.getAttribute('aria-label')).toContain('共 1 个采样点');
  fireEvent.change(floor, { target: { value: 'all' } });
  expect(document.querySelector('[data-layer="heat"]')?.getAttribute('aria-label')).toContain(`共 ${HEAT_POINTS.length} 个采样点`);
});

afterEach(() => {
  frames?.restore();
  frames = null;
  vi.restoreAllMocks();
});

function tick(): number {
  const value = document.querySelector('[data-replay-tick]')?.getAttribute('data-replay-tick');
  return value === null || value === undefined || value === '' ? Number.NaN : Number(value);
}

function play(): void {
  fireEvent.click(screen.getByRole('button', { name: '播放' }));
}

describe('the playback loop', () => {
  it('advances the playhead while playing', () => {
    renderView(<ReplayView.Body {...viewProps()} />);
    expect(tick()).toBe(149_000);
    expect(frames?.pending()).toBe(0);

    play();
    expect(document.querySelector('[data-playing="true"]')).not.toBeNull();
    expect(frames?.pending()).toBe(1);

    // The first callback only establishes a baseline; the second releases a
    // step, because the loop accumulates and fires at STEP_MS.
    frames?.flush(100);
    expect(tick()).toBe(149_000);
    frames?.flush(100);
    // 0.1 s at 1× on a 64-tick stream.
    expect(tick()).toBeCloseTo(149_006.4);
    frames?.flush(100);
    expect(tick()).toBeCloseTo(149_012.8);
  });

  it('stops the loop when unmounted, and the queue really is empty', () => {
    const updateContext = vi.fn();
    const view = renderView(<ReplayView.Body {...viewProps({ updateContext })} />);

    play();
    frames?.flush(100);
    frames?.flush(100);
    const advanced = tick();
    expect(advanced).toBeGreaterThan(149_000);
    // Playing, so exactly one callback is outstanding.
    expect(frames?.pending()).toBe(1);

    const writesBefore = updateContext.mock.calls.length;
    view.unmount();

    // The effect's teardown cancelled the outstanding handle.
    expect(frames?.pending()).toBe(0);

    // And nothing revives it: flushing an empty queue runs nothing, schedules
    // nothing, and writes no more addresses.
    frames?.flush(100);
    frames?.flush(100);
    expect(frames?.pending()).toBe(0);
    expect(updateContext.mock.calls.length).toBe(writesBefore);
  });

  it('stops the loop on pause as well as on unmount', () => {
    renderView(<ReplayView.Body {...viewProps()} />);
    play();
    frames?.flush(100);
    expect(frames?.pending()).toBe(1);

    fireEvent.click(screen.getByRole('button', { name: '暂停' }));
    expect(frames?.pending()).toBe(0);
  });

  it('throttles the address instead of writing it on every step', () => {
    const updateContext = vi.fn<(patch: MatchContextPatch, options?: MatchContextUpdateOptions) => void>();
    renderView(<ReplayView.Body {...viewProps({ updateContext })} />);

    play();
    // Eight steps of 100 ms is 0.8 s of wall clock — inside one throttle window.
    for (let index = 0; index < 9; index += 1) frames?.flush(100);

    const tickWrites = updateContext.mock.calls.filter(([patch]) => patch.tick !== undefined);
    expect(tickWrites.length).toBe(1);
    // A scrub is not navigation.
    expect(tickWrites[0]?.[1]).toEqual({ replace: true });
  });

  it('writes the address at once for a deliberate seek', () => {
    const updateContext = vi.fn<(patch: MatchContextPatch, options?: MatchContextUpdateOptions) => void>();
    renderView(<ReplayView.Body {...viewProps({ updateContext })} />);

    fireEvent.click(screen.getByRole('button', { name: '跳到出点' }));

    const tickWrites = updateContext.mock.calls.filter(([patch]) => patch.tick !== undefined);
    expect(tickWrites).toHaveLength(1);
    expect(tickWrites[0]?.[0].tick).toBe(149_512);
  });
});

describe('the layer switches', () => {
  it('paints the heat overlay only once it is switched on', async () => {
    const { container } = renderView(<ReplayView.Body {...viewProps({ context: { round: 21 } })} />);
    expect(document.querySelector('[data-layer="heat"]')).toBeNull();
    expect(container.querySelector('[data-replay-heat-key]')).toBeNull();

    const trigger = screen.getByRole('button', { name: '图层' });
    trigger.focus();
    fireEvent.click(trigger);
    fireEvent.click(screen.getByRole('checkbox', { name: '热力叠加' }));

    const heat = document.querySelector('[data-layer="heat"]');
    expect(heat).not.toBeNull();
    // Binned, not scattered: `HeatLayer` takes a distribution and the bin count
    // is what bounds the node count.
    expect(Number(heat?.getAttribute('data-bins'))).toBeGreaterThan(0);

    // The legend is on the canvas, not in the 图层 panel, so it is still there
    // to read once the panel closes and the user goes back to the map.
    const caption = screen.getByText(/当前统计：第 21 回合的位置事件/u);
    const key = container.querySelector('[data-replay-heat-key]') as HTMLElement;
    expect(key.contains(caption)).toBe(true);
    expect(screen.getByRole('dialog', { name: '回放图层' }).contains(caption)).toBe(false);
    // Inert to the pointer: the markers under its corner stay clickable.
    expect(key.className).toContain('pointer-events-none');

    fireEvent.keyDown(screen.getByRole('dialog', { name: '回放图层' }), { key: 'Escape' });
    expect(screen.queryByRole('dialog', { name: '回放图层' })).toBeNull();
    await vi.waitFor(() => {
      expect(document.activeElement).toBe(trigger);
    });
    expect(screen.getByText(/当前统计：第 21 回合的位置事件/u)).toBeTruthy();
  });

  /* 图层 used to open a rail in the flow beside the canvas, which took its
     width from the map. jsdom lays nothing out, so the claim is structural:
     the panel is portaled out of the view, and neither the view nor the
     canvas column gains or loses a node when it opens. */
  it('opens the layers as a floating panel that leaves the map where it is', async () => {
    const { container } = renderView(<ReplayView.Body {...viewProps()} />);
    const view = container.querySelector('[data-match-view="replay"]') as HTMLElement;
    const canvasColumn = (container.querySelector('[data-replay-transport]') as HTMLElement).parentElement as HTMLElement;
    const viewChildren = [...view.children];
    const columnChildren = [...canvasColumn.children];

    const trigger = screen.getByRole('button', { name: '图层' });
    trigger.focus();
    fireEvent.click(trigger);

    const panel = screen.getByRole('dialog', { name: '回放图层' });
    expect(trigger.getAttribute('aria-expanded')).toBe('true');
    expect(container.contains(panel)).toBe(false);
    expect([...view.children]).toHaveLength(viewChildren.length);
    viewChildren.forEach((child, index) => expect(view.children[index]).toBe(child));
    expect([...canvasColumn.children]).toHaveLength(columnChildren.length);
    columnChildren.forEach((child, index) => expect(canvasColumn.children[index]).toBe(child));

    // Non-modal: a switch flipped in the panel paints on the map underneath
    // while the panel stays open.
    fireEvent.click(screen.getByRole('checkbox', { name: '击杀事件' }));
    expect(document.querySelector('[data-layer="engagements"]')).not.toBeNull();
    expect(screen.getByRole('dialog', { name: '回放图层' })).toBe(panel);

    fireEvent.keyDown(panel, { key: 'Escape' });
    expect(screen.queryByRole('dialog', { name: '回放图层' })).toBeNull();
    await vi.waitFor(() => {
      expect(document.activeElement).toBe(trigger);
    });
    // Closing the panel keeps the layer it switched on.
    expect(document.querySelector('[data-layer="engagements"]')).not.toBeNull();
  });

  it('shows only the requested route without changing the playhead or hiding other players', () => {
    renderView(<ReplayView.Body {...viewProps({ context: { tick: 149_128, player: 'sable' } })} />);
    const routes = () => Array.from(document.querySelectorAll('[data-path]'), (item) => item.getAttribute('data-path'));
    expect(routes()).toEqual([]);
    fireEvent.click(screen.getByRole('radio', { name: '个人轨迹' }));
    expect(routes()).toEqual(['sable']);
    expect(document.querySelectorAll('[data-player-marker]')).toHaveLength(3);
    fireEvent.click(screen.getByRole('radio', { name: '全员轨迹' }));
    expect(routes()).toEqual(['kael', 'sable', 'corvin']);
    fireEvent.click(screen.getByRole('radio', { name: '隐藏轨迹' }));
    expect(document.querySelector('[data-layer="paths"]')).toBeNull();
    expect(tick()).toBe(149_128);
  });

  it('disables the single route without a selected player and keeps the all-player mode available', () => {
    const Provider = ReplayView.Provider!;
    renderView(<Provider><ReplayView.Body {...viewProps()} /></Provider>);
    fireEvent.click(screen.getByRole('radio', { name: '个人轨迹' }));
    fireEvent.change(screen.getByRole('combobox', { name: '选手' }), { target: { value: '' } });
    expect(screen.getByRole<HTMLButtonElement>('radio', { name: '个人轨迹' }).disabled).toBe(true);
    expect(screen.getByRole('radio', { name: '隐藏轨迹' }).getAttribute('aria-checked')).toBe('true');
    expect(document.querySelector('[data-layer="paths"]')).toBeNull();
    fireEvent.click(screen.getByRole('radio', { name: '全员轨迹' }));
    expect(document.querySelectorAll('[data-path]')).toHaveLength(3);
  });

  it('tracks the living sides and keeps the selected ring on a T player', () => {
    const { container } = renderView(<ReplayView.Body {...viewProps({ context: { player: 'sable' } })} />);
    const counts = () => ['CT', 'T'].map((side) => container.querySelector(`[data-legend="${side}"]`)?.textContent);
    expect(counts()).toEqual(['CT 1', 'T 2']);
    const selected = container.querySelector('[data-player-marker="sable"]')!;
    expect(selected.querySelector('[data-player-ring]')).not.toBeNull();
    expect(selected.querySelector('[data-player-facing]')?.getAttribute('class')).toContain('stroke-team-b');
    expect(container.querySelector('[data-legend="selected"]')?.textContent).toBe('Sable');
    fireEvent.click(screen.getByRole('button', { name: '跳到出点' }));
    expect(counts()).toEqual(['CT 1', 'T 0']);
    expect(container.querySelector('[data-legend="selected"]')).toBeNull();
  });
});

describe('selection', () => {
  it('creates a recordable Project clip from manually marked Demo in and out points', () => {
    const onAdd = vi.fn();
    renderView(<ReplayView.Body {...viewProps({ onAdd, addDisabled: false })} />);

    fireEvent.click(screen.getByRole('button', { name: '设入点' }));
    fireEvent.click(screen.getByRole('button', { name: '下一帧' }));
    fireEvent.click(screen.getByRole('button', { name: '设出点' }));
    fireEvent.click(screen.getByRole('button', { name: '把选段加入作品' }));

    expect(onAdd).toHaveBeenCalledWith(expect.objectContaining({
      playerId: 'kael',
      startTick: 149_000,
      endTick: 149_001,
      tickRate: 64,
    }));
  });

  it('omits the redundant Inspector 加入作品 CTA without a valid tick or round range and enables it once In/Out points are marked', () => {
    const onAdd = vi.fn();
    const props = viewProps({ onAdd, addDisabled: false });
    const Provider = ReplayView.Provider!;
    const Inspector = ReplayView.Inspector!;
    renderView(<Provider><ReplayView.Body {...props} /><Inspector {...props} /></Provider>);

    // No `?player=`: the view follows Kael by default, yet without a round,
    // highlight, or In/Out range the transport CTA stays disabled and the
    // Inspector omits the redundant duplicate button.
    expect(screen.getByRole<HTMLSelectElement>('combobox', { name: '选手' }).value).toBe('kael');
    const createClip = screen.getByRole<HTMLButtonElement>('button', { name: '把选段加入作品' });
    expect(createClip.disabled).toBe(true);
    expect(document.querySelector('[data-match-add-to-video]')).toBeNull();

    // Once distinct In/Out points are marked, both CTAs become eligible and
    // submit the same recordable tick range for the followed player.
    fireEvent.click(screen.getByRole('button', { name: '设入点' }));
    fireEvent.click(screen.getByRole('button', { name: '下一帧' }));
    fireEvent.click(screen.getByRole('button', { name: '设出点' }));
    const enabledCreateClip = screen.getByRole<HTMLButtonElement>('button', { name: '把选段加入作品' });
    const enabledAdd = document.querySelector('[data-match-add-to-video]') as HTMLButtonElement;
    expect(enabledCreateClip.disabled).toBe(false);
    expect(enabledAdd.disabled).toBe(false);
    fireEvent.click(enabledAdd);
    expect(onAdd).toHaveBeenCalledWith(expect.objectContaining({
      playerId: 'kael',
      startTick: 149_000,
      endTick: 149_001,
      tickRate: 64,
    }));
  });

  it('toggles the docked Inspector panel from the replay toolbar for full-width viewing', () => {
    const props = viewProps();
    const Provider = ReplayView.Provider!;
    const Inspector = ReplayView.Inspector!;
    renderView(<Provider><ReplayView.Body {...props} /><Inspector {...props} /></Provider>);

    expect(document.querySelector('[data-inspector="docked"]')).not.toBeNull();
    fireEvent.click(screen.getByRole('button', { name: '隐藏详情' }));
    expect(document.querySelector('[data-inspector="docked"]')).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: '显示详情' }));
    expect(document.querySelector('[data-inspector="docked"]')).not.toBeNull();
  });

  it('lets the Inspector add a selected round with its tick bounds and followed player', () => {
    const onAdd = vi.fn();
    const props = viewProps({ onAdd, addDisabled: false, context: { round: 21 } });
    const Provider = ReplayView.Provider!;
    const Inspector = ReplayView.Inspector!;
    renderView(<Provider><ReplayView.Body {...props} /><Inspector {...props} /></Provider>);

    const add = document.querySelector('[data-match-add-to-video]') as HTMLButtonElement;
    expect(add.disabled).toBe(false);
    fireEvent.click(add);
    expect(onAdd).toHaveBeenCalledWith(expect.objectContaining({
      round: 21,
      playerId: 'kael',
      startTick: 148_920,
      endTick: 150_440,
    }));
  });

  it('focuses a player through the address, not through local state', () => {
    const updateContext = vi.fn<(patch: MatchContextPatch, options?: MatchContextUpdateOptions) => void>();
    renderView(<ReplayView.Body {...viewProps({ updateContext })} />);

    fireEvent.change(screen.getByRole('combobox', { name: '选手' }), { target: { value: 'kael' } });
    expect(updateContext).toHaveBeenCalledWith({ player: 'kael' });
  });

  it('takes a duel on the canvas to its tick and its evidence id', () => {
    const updateContext = vi.fn<(patch: MatchContextPatch, options?: MatchContextUpdateOptions) => void>();
    renderView(<ReplayView.Body {...viewProps({ updateContext, context: { round: 21 } })} />);

    fireEvent.click(screen.getByRole('button', { name: '图层' }));
    fireEvent.click(screen.getByRole('checkbox', { name: '击杀事件' }));
    const duel = document.querySelector('[data-engagement="e-kill-sable"]');
    expect(duel).not.toBeNull();
    fireEvent.click(duel as Element);

    expect(updateContext).toHaveBeenCalledWith(
      { evidence: 'e-kill-sable', tick: 149_128 },
      { replace: true },
    );
  });
});

it('switches the primary view without resetting playback or the selected range', () => {
  renderView(<ReplayView.Body {...viewProps()} />);
  fireEvent.click(screen.getByRole('button', { name: '设入点' }));
  play();
  frames?.flush(100);
  frames?.flush(100);
  const before = tick();
  fireEvent.click(screen.getByRole('radio', { name: '3D 视图' }));
  expect(screen.getByTestId('scene-preview').getAttribute('data-tick')).toBe(String(before));
  expect(document.querySelector('[data-layer="players"]')).toBeNull();
  frames?.flush(100);
  expect(tick()).toBeGreaterThan(before);
  fireEvent.click(screen.getByRole('radio', { name: '2D 地图' }));
  expect(screen.queryByTestId('scene-preview')).toBeNull();
  expect(document.querySelector('[data-layer="players"]')).not.toBeNull();
  expect(document.querySelector('[data-replay-clip-range]')?.textContent).toContain('38:48.125');
  expect(screen.getByRole('button', { name: '暂停' })).toBeTruthy();
});

it('shows a loading state in 3D view while replay frames are still pending', () => {
  vi.mocked(useMatchReplay).mockReturnValue(queryResult(undefined, { isPending: true }) as never);
  renderView(<ReplayView.Body {...viewProps()} />);
  fireEvent.click(screen.getByRole('radio', { name: '3D 视图' }));
  expect(document.querySelector('[data-replay-3d-loading]')).not.toBeNull();
  expect(screen.getByText('正在加载回放数据')).toBeTruthy();
  expect(screen.queryByTestId('scene-preview')).toBeNull();
});
