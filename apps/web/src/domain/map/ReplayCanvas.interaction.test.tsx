import { act, fireEvent } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { renderInteractive } from '../../test/render';
import { MapCanvas, MAP_CANVAS_EXTENT } from './MapCanvas';
import { PlayerLayer, ReplayCanvas } from './ReplayCanvas';
import type { PlayerMarker } from './replayModel';

const MARKER: PlayerMarker = {
  playerId: 's1mple',
  playerName: 's1mple',
  initial: 'S',
  x: 0,
  y: 0,
  z: 0,
  side: 'CT',
  team: 'A',
  health: 100,
  weapon: 'awp',
  yaw: 0,
};

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe('ReplayCanvas screen annotations', () => {
  it('keeps marker size and identity readable across canvas resizes without moving its world anchor', () => {
    let width = 240;
    const updates: (() => void)[] = [];
    const disconnect = vi.fn();
    vi.stubGlobal('ResizeObserver', class {
      constructor(update: () => void) { updates.push(update); }
      observe() {}
      disconnect = disconnect;
    });
    vi.spyOn(SVGElement.prototype, 'getBoundingClientRect').mockImplementation(
      () => new DOMRect(0, 0, width, width),
    );
    const onSelect = vi.fn();
    const view = renderInteractive(
      <MapCanvas mapName="de_mirage" label="Mirage">
        {(projection) => (
          <PlayerLayer projection={projection} markers={[MARKER]} onSelectPlayer={onSelect} />
        )}
      </MapCanvas>,
    );
    const marker = () => view.container.querySelector('[data-player-marker="s1mple"]')!;
    const label = () => marker().querySelector('text')!;
    const rect = () => marker().querySelector('rect')!;
    const anchor = () => [label().getAttribute('x'), label().getAttribute('y')];
    const initialAnchor = anchor();
    const physicalLabelSize = () => Number(label().getAttribute('font-size')) * width / MAP_CANVAS_EXTENT;
    const physicalMarkerSize = () => Number(rect().getAttribute('width')) * width / MAP_CANVAS_EXTENT;

    expect(physicalLabelSize()).toBeCloseTo(13);
    expect(physicalMarkerSize()).toBeCloseTo(24);
    expect(rect().getAttribute('class')).toContain('fill-bg');
    expect(updates).toHaveLength(1);

    for (const nextWidth of [720, 300]) {
      act(() => { width = nextWidth; updates[0]!(); });
      expect(physicalLabelSize()).toBeCloseTo(13);
      expect(physicalMarkerSize()).toBeCloseTo(24);
      expect(anchor()).toEqual(initialAnchor);
    }
    fireEvent.click(marker());
    expect(onSelect).toHaveBeenCalledWith('s1mple');
    view.unmount();
    expect(disconnect).toHaveBeenCalledOnce();
  });
});

describe('ReplayCanvas match state', () => {
  const canvas = (bomb: boolean) => renderInteractive(
    <ReplayCanvas
      mapName="de_mirage" label="Mirage"
      layers={{ players: true, paths: false, kills: false, heat: false, utilities: false, bomb }}
      bomb={{ position: [-700, -780, 0], state: 'defused', carrier_id: null }}
      focusBounds={{ minimum: { x: -900, y: -900 }, maximum: { x: 100, y: 100 } }}
      markers={[MARKER, { ...MARKER, playerId: 'above', z: 300 }, { ...MARKER, playerId: 'below', z: -300 }, { ...MARKER, playerId: 'far', x: 3_000 }]}
      projectiles={[]} projectileTrails={[]} seconds={0} paths={[]} engagements={[]}
      distribution={{ bins: [], gridSize: 1, steps: 1, sampleCount: 0, skippedCount: 0, minWeight: 0, maxWeight: 0 }}
      selectedPlayerId="s1mple" onSelectPlayer={() => undefined}
      selectedEngagementId={null} onSelectEngagement={() => undefined}
    />,
  );

  it('draws the recorded C4 state, the focused window and who is on another level', () => {
    const view = canvas(true);
    expect(view.container.querySelector('[data-bomb-phase="defused"]')).not.toBeNull();
    expect(view.container.querySelector('[data-map-focus="bounded"]')).not.toBeNull();
    const level = (id: string) => view.container.querySelector(`[data-player-marker="${id}"]`)!.getAttribute('data-level');
    expect([level('s1mple'), level('above'), level('below')]).toEqual(['same', 'above', 'below']);
    expect(view.container.querySelectorAll('[data-player-level]')).toHaveLength(2);
    const far = view.container.querySelector('[data-player-marker="far"]')!;
    expect(far.getAttribute('data-pinned')).toBe('true');
    expect(far.querySelector('[data-player-facing]')).toBeNull();
    expect(Number(far.querySelector('text')!.getAttribute('x'))).toBeLessThan(MAP_CANVAS_EXTENT);
    view.unmount();
  });

  it('hides the C4 with its layer', () => {
    const view = canvas(false);
    expect(view.container.querySelector('[data-layer="bomb"]')).toBeNull();
    view.unmount();
  });
});
