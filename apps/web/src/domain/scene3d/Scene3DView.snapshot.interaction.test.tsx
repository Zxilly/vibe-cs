import { waitFor } from '@testing-library/react';
import { describe, expect, it, type vi } from 'vitest';

import type { CameraPoseDiagnostic, CameraSample, ReplayFrameRecord } from '../../shared/desktop/dto';
import { renderInteractive } from '../../test/render';
import { setNativeScene3DApiForTests } from './nativeScene3d';
import { Scene3DView } from './Scene3DView';
import {
  makeMockApi,
  sampleFrames,
  setupScene3DCanvasMocks,
} from './scene3dView/test/scene3dTestHarness';

setupScene3DCanvasMocks();

describe('Scene3DView (frame snapshots and world dynamics)', () => {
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

    await waitFor(() =>
      expect(api.renderFrame).toHaveBeenCalledWith(
        expect.any(String),
        expect.any(Number),
        expect.any(Number),
        expect.anything(),
      ),
    );
    const snapshot = (api.renderFrame as ReturnType<typeof vi.fn>).mock.lastCall![3];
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

  it('populates breakable/bomb events, roundDecalEvents, and observer flash fields', async () => {
    const api = makeMockApi();
    setNativeScene3DApiForTests(api);

    const richFrames: readonly ReplayFrameRecord[] = [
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
            weapon_item: 7,
            weapon_paint: { kit: 180, seed: 7, wear: 0.1 },
            motion: {
              airborne: false,
              planting: false,
              defusing: false,
              flash_remaining: 2.5,
              scoped: false,
              zoom_level: 0,
              fov_override: null,
              on_ladder: false,
              silencer_on: null,
              needs_bolt_action: false,
              pin_pulled: false,
              throw_strength: null,
              active_weapon_ammo: 30,
              active_weapon_entity: 501,
              pawn_entity: 11,
              aim_punch_pitch: 0,
              aim_punch_yaw: 0,
              view_punch: null,
              flash_max_alpha: 255,
              flash_onset_tick: 68,
              eye_offset_z: 64,
              left_handed: false,
              viewmodel_fov: 68,
              viewmodel_offset: [1.25, -0.5, -1.75],
              weapon_switch_tick: null, stride_phase: null,
            },
          },
          {
            id: 'p2',
            name: 'Bravo',
            team: 'B',
            side: 'T',
            position: [200, 200, 10],
            yaw: 0,
            pitch: 0,
            health: 100,
            armor: 100,
            alive: true,
            weapon: 'weapon_awp',
            input: null,
            character: null,
            duck: 0,
            weapon_item: 9,
            weapon_paint: { kit: 344, seed: 9, wear: 0.05 },
          },
        ],
        projectiles: [],
        bomb: { position: [500, 500, 20], state: 'planted', carrier_id: null },
      },
      {
        tick: 120,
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
            weapon_item: 7,
            weapon_paint: { kit: 180, seed: 7, wear: 0.1 },
            motion: {
              airborne: false,
              planting: false,
              defusing: false,
              flash_remaining: 3.0,
              scoped: false,
              zoom_level: 0,
              fov_override: null,
              on_ladder: false,
              silencer_on: null,
              needs_bolt_action: false,
              pin_pulled: false,
              throw_strength: null,
              active_weapon_ammo: 30,
              active_weapon_entity: 501,
              pawn_entity: 11,
              aim_punch_pitch: 0,
              aim_punch_yaw: 0,
              view_punch: null,
              flash_max_alpha: 255,
              flash_onset_tick: 118,
              eye_offset_z: 64,
              left_handed: false,
              viewmodel_fov: 68,
              viewmodel_offset: [1.25, -0.5, -1.75],
              weapon_switch_tick: null, stride_phase: null,
            },
          },
          {
            id: 'p2',
            name: 'Bravo',
            team: 'B',
            side: 'T',
            position: [200, 200, 10],
            yaw: 0,
            pitch: 0,
            health: 0,
            armor: 0,
            alive: false,
            weapon: 'weapon_awp',
            input: null,
            character: null,
            duck: 0,
            weapon_item: 9,
            weapon_paint: { kit: 344, seed: 9, wear: 0.05 },
          },
        ],
        projectiles: [],
        bomb: { position: [500, 500, 20], state: 'exploded', carrier_id: null },
      },
    ];

    const rounds = [{ startTick: 0, endTick: 200 }];
    const replayEvents = {
      hurtEvents: [
        { tick: 40, victim_player_id: 'p2', attacker_player_id: 'p1', hitgroup: 2, damage: 45, headshot: false, armor_damage: 5 },
      ],
      deathEvents: [
        { tick: 105, victim_player_id: 'p2', attacker_player_id: 'p1', weapon_item: 7, hitgroup: 1, headshot: true, penetrated: 0, noscope: false, throughsmoke: false },
      ],
    };

    const { rerender } = renderInteractive(
      <Scene3DView
        mapName="de_inferno"
        frames={richFrames}
        bulletTraces={[{ tick: 30, start: [0, 0, 64], end: [100, 0, 64] }]}
        heDetonations={[{ tick: 60, entity_id: 77, position: [150, 150, 16] }]}
        dynamicProps={[
          {
            id: 99,
            kind: 'breakable',
            spawn_origin: [300, 100, 40],
            spawn_angles: [0, 0, 0],
            name: 'glass_panel',
            states: [
              { tick: 100, intact: true, angles: [0, 0, 0], interpolate: false },
              { tick: 119, intact: false, angles: [0, 0, 0], interpolate: false },
            ],
          },
        ]}
        replayEvents={replayEvents}
        rounds={rounds}
        tick={120}
        tickRate={64}
        selectedPlayerId="p1"
      />,
    );

    await waitFor(() =>
      expect(api.renderFrame).toHaveBeenCalledWith(
        expect.any(String),
        expect.any(Number),
        expect.any(Number),
        expect.anything(),
      ),
    );
    const snap120 = (api.renderFrame as ReturnType<typeof vi.fn>).mock.lastCall![3];
    expect(snap120.flashMode).toBe('observer');
    expect(snap120).not.toHaveProperty('droppedWeapons');
    expect(snap120.events.some((e: { kind: string; entityIndex?: number }) => e.kind === 'breakable' && e.entityIndex === 99)).toBe(true);
    expect(snap120.events.some((e: { kind: string; event?: string }) => e.kind === 'bomb' && e.event === 'exploded')).toBe(true);
    // Full round decals up to tick 120: impact@30 + hurt@40 + he@60 + kill@105 + bomb exploded@120 = 5.
    expect(snap120.roundDecalEvents).toHaveLength(5);
    expect(snap120.roundDecalRevision).toBeGreaterThan(0);

    // Seek backward to tick 100: decals deterministically reflect [0..100] (impact@30, hurt@40, he@60),
    // and flashCaptureOnsetTick picks up next frame's onset (118 > 100).
    rerender(
      <Scene3DView
        mapName="de_inferno"
        frames={richFrames}
        bulletTraces={[{ tick: 30, start: [0, 0, 64], end: [100, 0, 64] }]}
        heDetonations={[{ tick: 60, entity_id: 77, position: [150, 150, 16] }]}
        dynamicProps={[
          {
            id: 99,
            kind: 'breakable',
            spawn_origin: [300, 100, 40],
            spawn_angles: [0, 0, 0],
            name: 'glass_panel',
            states: [
              { tick: 100, intact: true, angles: [0, 0, 0], interpolate: false },
              { tick: 119, intact: false, angles: [0, 0, 0], interpolate: false },
            ],
          },
        ]}
        replayEvents={replayEvents}
        rounds={rounds}
        tick={100}
        tickRate={64}
        selectedPlayerId="p1"
      />,
    );

    await waitFor(() => {
      const last = (api.renderFrame as ReturnType<typeof vi.fn>).mock.lastCall?.[3];
      expect(last?.tick).toBe(100);
    });
    const snap100 = (api.renderFrame as ReturnType<typeof vi.fn>).mock.lastCall![3];
    expect(snap100.roundDecalEvents).toHaveLength(3);
    expect(snap100.players[0].flashMaxAlpha).toBe(255);
    expect(snap100.players[0].flashRemaining).toBe(2.5);
    expect(snap100.players[0].flashDuration).toBeCloseTo(3.0, 5);
    expect(snap100.players[0].flashOnsetTick).toBe(68);
    expect(snap100.players[0].flashCaptureOnsetTick).toBe(118);
  });
});
