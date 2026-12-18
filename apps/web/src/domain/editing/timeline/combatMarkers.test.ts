import { describe, expect, it } from 'vitest';

import type { DemoTimelineEvents, TimelineClip } from '../../../shared/desktop/dto';
import type { AnalysisWorkspace } from '../../../shared/desktop/viewModels';
import { formatCombatWeaponLabel, timelineCombatMarkers } from './combatMarkers';

const BASE_CLIP: TimelineClip = {
  id: 'clip-1',
  name: 'Inferno R9 · NiKo',
  capture_intent: {
    demo_id: 'demo-1',
    highlight_id: null,
    player_id: 'p-niko',
    start_tick: 1000,
    end_tick: 2000,
    pre_roll_seconds: 0,
    post_roll_seconds: 0,
    victim_pov: false,
    camera_keys: [],
    camera_style: 'pov',
    presentation: null,
  },
  material: { kind: 'planned' },
  placement: {
    start: 2,
    duration: 10,
    source_in: 0,
    source_out: 10,
    speed: 1,
    reverse: false,
    frame_hold_source_time: null,
    volume: 1,
    pan: 0,
    enabled: true,
  },
  transform: { x: 0, y: 0, scale_x: 1, scale_y: 1, rotation: 0, opacity: 1 },
  effects: [],
  transitions: { video_in: null, video_out: null, audio_in: null, audio_out: null },
  text: null,
  metadata: {},
  group_id: null,
  link_group_id: null,
  keyframes: [],
  speed_segments: [],
};

describe('combatMarkers', () => {
  it('formats standard CS2 weapon codes into readable display labels', () => {
    expect(formatCombatWeaponLabel('weapon_ak47')).toBe('AK-47');
    expect(formatCombatWeaponLabel('m4a1_silencer')).toBe('M4A1-S');
    expect(formatCombatWeaponLabel('knife_butterfly')).toBe('Knife');
    expect(formatCombatWeaponLabel(null)).toBeNull();
  });

  it('derives multi-kill sequences and enriches kills/deaths with persisted analysis metadata', () => {
    const events: Record<string, DemoTimelineEvents> = {
      'demo-1': {
        tick_rate: 100,
        players: {
          'p-niko': {
            shots: [1100, 1300],
            kills: [1200, 1450],
            deaths: [1800],
          },
        },
      },
    };
    const analysis = {
      players: [
        { id: 'p-niko', name: 'NiKo' },
        { id: 'p-fallen', name: 'FalleN' },
        { id: 'p-kscerato', name: 'KSCERATO' },
      ],
      rounds: [
        {
          number: 9,
          start_tick: 900,
          end_tick: 2100,
          winner: 'CT',
          reason: 'elimination',
          team_a_score: 5,
          team_b_score: 3,
          events: [
            {
              id: 'ev-1', tick: 1200, seconds: 12, kind: 'kill',
              actor: 'p-niko', target: 'p-fallen', weapon: 'ak47',
              headshot: true, penetrated: false, position: null, detail: {},
            },
            {
              id: 'ev-2', tick: 1450, seconds: 14.5, kind: 'kill',
              actor: 'p-niko', target: 'p-kscerato', weapon: 'ak47',
              headshot: false, penetrated: true, position: null, detail: {},
            },
            {
              id: 'ev-3', tick: 1800, seconds: 18, kind: 'kill',
              actor: 'p-fallen', target: 'p-niko', weapon: 'awp',
              headshot: true, penetrated: false, position: null, detail: {},
            },
          ],
        },
      ],
    } as unknown as AnalysisWorkspace;

    const markers = timelineCombatMarkers([BASE_CLIP], events, { 'demo-1': analysis });
    const kills = markers.filter((marker) => marker.kind === 'kills');
    const deaths = markers.filter((marker) => marker.kind === 'deaths');

    expect(kills).toHaveLength(2);
    expect(kills[0]).toMatchObject({
      tick: 1200,
      time: 4,
      multiKillIndex: 1,
      multiKillTotal: 2,
      headshot: true,
      penetrated: false,
      weapon: 'AK-47',
      playerName: 'NiKo',
      opponentName: 'FalleN',
    });
    expect(kills[1]).toMatchObject({
      tick: 1450,
      time: 6.5,
      multiKillIndex: 2,
      multiKillTotal: 2,
      headshot: false,
      penetrated: true,
      weapon: 'AK-47',
      playerName: 'NiKo',
      opponentName: 'KSCERATO',
    });
    expect(deaths).toHaveLength(1);
    expect(deaths[0]).toMatchObject({
      tick: 1800,
      time: 10,
      headshot: true,
      weapon: 'AWP',
      playerName: 'NiKo',
      opponentName: 'FalleN',
    });
  });
});
