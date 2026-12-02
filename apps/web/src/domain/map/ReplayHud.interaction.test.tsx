import { describe, expect, it } from 'vitest';

import { renderInteractive } from '../../test/render';
import type { ReplayProjectileRecord } from '../../shared/desktop/dto';
import { GameIconsProvider, type HudIcon } from '../hud/GameIcon';
import { ReplayCanvas } from './ReplayCanvas';
import type { PlayerMarker } from './replayModel';

const ICONS = new Map<string, HudIcon>(
  ['equipment/smokegrenade', 'equipment/molotov'].map((name) => [name, { url: `blob:${name}`, ratio: 0.5 }]),
);

const marker = (playerId: string, health: number, x: number): PlayerMarker => ({
  playerId, playerName: playerId, initial: playerId[0]!.toUpperCase(), x, y: 0, z: 0,
  side: 'T', team: 'A', health, weapon: 'ak47', yaw: 0,
});

const utility = (id: string, kind: string, phase: 'flying' | 'effect', radius: number | null): ReplayProjectileRecord => ({
  id, owner_id: null, kind, phase, start_tick: 0, end_tick: 640, position: [0, 0, 0], active: true, radius, masks_vision: false, flames: [],
});

const canvas = (seconds: number, icons: ReadonlyMap<string, HudIcon> = ICONS) => (
  <GameIconsProvider value={icons}>
    <ReplayCanvas
      mapName="de_mirage" label="radar"
      layers={{ players: true, paths: false, kills: false, heat: false, utilities: true, bomb: false }}
      markers={[marker('full', 100, -200), marker('hurt', 37, 200)]}
      projectiles={[utility('fire', 'molotov', 'effect', 150), utility('ct-fire', 'incendiary', 'effect', 150), utility('smoke', 'smoke', 'flying', null), utility('he', 'he_event', 'effect', 0), utility('thrown', 'inferno', 'flying', null)]}
      projectileTrails={[]} seconds={seconds} bomb={null} paths={[]} engagements={[]}
      distribution={{ bins: [], gridSize: 1, steps: 1, sampleCount: 0, skippedCount: 0, minWeight: 0, maxWeight: 0 }}
      selectedPlayerId={null} onSelectPlayer={() => undefined}
      selectedEngagementId={null} onSelectEngagement={() => undefined}
    />
  </GameIconsProvider>
);

const flames = (container: HTMLElement) => [...container.querySelectorAll('[data-fire] path')].map((path) => path.getAttribute('d'));

describe('player health on the radar', () => {
  it('draws a bar for everyone and the number only for the hurt', () => {
    const { container } = renderInteractive(canvas(0));
    const player = (id: string) => container.querySelector(`[data-player-marker="${id}"]`)!;
    const height = (id: string) => Number(player(id).querySelector('[data-player-health]')!.getAttribute('height'));

    expect(height('hurt') / height('full')).toBeCloseTo(0.37);
    expect(player('hurt').querySelector('[data-player-health-text]')?.textContent).toBe('37');
    expect(player('full').querySelector('[data-player-health-text]')).toBeNull();
  });
});

describe('utility on the radar', () => {
  it('shows the game icon where it has one and a dot where it has none', () => {
    const { container } = renderInteractive(canvas(0));
    const shape = (id: string) => container.querySelector(`[data-projectile="${id}"]`)!;

    expect(shape('thrown').querySelector('[data-utility-icon]')?.getAttribute('href')).toBe('blob:equipment/molotov');
    /* A burning area is drawn as flames, which a badge would cover. */
    expect(shape('fire').querySelector('[data-fire]')).not.toBeNull();
    expect(shape('fire').querySelector('[data-utility-icon]')).toBeNull();
    expect(shape('ct-fire').querySelector('[data-fire]')).not.toBeNull();
    expect(shape('smoke').querySelector('[data-utility-icon]')?.getAttribute('href')).toBe('blob:equipment/smokegrenade');
    expect(shape('he').querySelector('[data-utility-icon]')).toBeNull();
    expect(shape('he').querySelector('circle')).not.toBeNull();
  });

  it('moves the flames with replay time and holds them while it stands still', () => {
    const view = renderInteractive(canvas(10));
    const first = flames(view.container);

    view.rerender(canvas(10));
    expect(flames(view.container)).toEqual(first);
    view.rerender(canvas(10.1));
    expect(first.length).toBeGreaterThan(0);
    expect(flames(view.container)).not.toEqual(first);
  });
});
