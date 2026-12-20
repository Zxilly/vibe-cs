import { describe, expect, it } from 'vitest';

import { decodeReplayBinary } from '../data/replayBinary';
import { mockReplayBinary } from './mockReplay';

describe('browser replay fixture', () => {
  it('uses the production reader, base 16-tick and highlight 8-tick samples', async () => {
    const replay = await decodeReplayBinary(await mockReplayBinary({
      tick_rate: 64,
      rounds: [{ number: 1, start_tick: 0, end_tick: 1024 }],
      players: Array.from({ length: 10 }, (_, index) => ({ steam_id: `7656119800000000${index}`, name: `Player ${index}`, team: index < 5 ? 'A' : 'B' })),
      highlights: [{ start_tick: 256, end_tick: 512 }],
    }));
    expect(replay.frames).toHaveLength(81);
    expect(replay.frames.slice(0, 3).map((frame) => frame.tick)).toEqual([0, 16, 32]);
    expect(replay.frames.filter((frame) => frame.tick >= 256 && frame.tick <= 280).map((frame) => frame.tick)).toEqual([256, 264, 272, 280]);
    expect(replay.frames.every((frame) => frame.players.length === 10 && frame.players.every((player) => Number.isFinite(player.pitch)))).toBe(true);
    const flightAt = (tick: number) => replay.frames.find((frame) => frame.tick === tick)?.projectiles.find((p) => p.phase === 'flying');
    expect(flightAt(320)?.angles).toEqual([-45, 40, 0]);
    expect(flightAt(360)?.angles).toEqual([-16.875, 40, -135]);
    expect(replay.frames.every((frame) => frame.projectiles.every((p) => p.phase === 'flying' || p.angles === undefined))).toBe(true);
    expect(replay.frames.some((frame) => frame.projectiles.some((projectile) => projectile.phase === 'effect'))).toBe(true);
    const players = replay.frames.flatMap((frame) => frame.players);
    expect(new Set(players.map((player) => `${player.side}/${player.character}`))).toEqual(new Set(['T/5036', 'CT/5037']));
    expect(players.every((player) => player.weapon_paint !== null && [7, 9].includes(player.weapon_item!))).toBe(true);
    expect(players.some((player) => player.duck > 0 && player.duck < 1)).toBe(true);
    const flames = replay.frames.flatMap((frame) => frame.projectiles.filter((projectile) => projectile.kind === 'inferno').map((projectile) => projectile.flames.length));
    expect(Math.min(...flames)).toBeGreaterThan(0);
    expect(Math.max(...flames)).toBeGreaterThan(1);
    const kinds = new Set(replay.frames.flatMap((frame) => frame.projectiles.filter((projectile) => projectile.phase === 'effect').map((projectile) => projectile.kind)));
    expect(kinds).toEqual(new Set(['smoke', 'inferno', 'he', 'flash', 'decoy']));
    // A frame at the detonation samples a burst shorter than the 16-tick cadence.
    const he = replay.frames.find((frame) => frame.projectiles.some((projectile) => projectile.kind === 'he'));
    expect(he?.tick).toBe(he?.projectiles.find((projectile) => projectile.kind === 'he')?.start_tick);
  });
});
