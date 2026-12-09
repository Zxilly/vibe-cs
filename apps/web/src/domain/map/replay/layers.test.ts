import { describe, expect, it } from 'vitest';

import type { ReplayFrameRecord } from '../../../shared/desktop/dto';
import { buildEngagements, buildPlayerTracks, playerMarkers, type RoundEvent } from './layers';

describe('replay map layers side contract', () => {
  it('reads player.side when player.team holds roster slot A/B', () => {
    const frame: ReplayFrameRecord = {
      tick: 128,
      players: [
        {
          id: 'p-ct',
          name: 'NiKo',
          team: 'A',
          side: 'CT',
          position: [100, 200, 10],
          yaw: 90,
          pitch: 0,
          health: 100,
          armor: 100,
          alive: true,
          weapon: 'weapon_m4a1',
          input: null,
          character: null,
          duck: 0,
          weapon_item: null,
          weapon_paint: null,
        },
        {
          id: 'p-t',
          name: 'FalleN',
          team: 'B',
          side: 'T',
          position: [300, 400, 10],
          yaw: -90,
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
    };

    const paths = buildPlayerTracks([frame], 0);
    expect(paths.paths.find((p) => p.playerId === 'p-ct')?.side).toBe('CT');
    expect(paths.paths.find((p) => p.playerId === 'p-t')?.side).toBe('T');

    const markers = playerMarkers(frame);
    expect(markers.find((m) => m.playerId === 'p-ct')).toMatchObject({ side: 'CT', team: 'A' });
    expect(markers.find((m) => m.playerId === 'p-t')).toMatchObject({ side: 'T', team: 'B' });

    const killEvent: RoundEvent = {
      round: 1,
      event: {
        id: 'kill-1',
        tick: 128,
        seconds: 2,
        kind: 'kill',
        actor: 'p-ct',
        target: 'p-t',
        weapon: 'weapon_m4a1',
        headshot: false,
        penetrated: false,
        position: [100, 200, 10],
        detail: {},
      },
    };
    const duels = buildEngagements([killEvent], [frame]);
    expect(duels.engagements).toHaveLength(1);
    expect(duels.engagements[0]?.attacker.side).toBe('CT');
    expect(duels.engagements[0]?.victim.side).toBe('T');
  });
});
