import { afterEach, describe, expect, it, vi } from 'vitest';

const invokeMock = vi.hoisted(() => vi.fn());

vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

import { commands } from './client';
import { playerDirectoryItem } from './test/clientFixtures';

describe('desktop player client commands', () => {
  afterEach(() => {
    invokeMock.mockReset();
    vi.unstubAllGlobals();
  });

  it('sends the exact scanned-directory player sort before pagination', async () => {
    invokeMock.mockResolvedValue({
      items: [], total: 0, page: 2, page_size: 24,
      coverage: { projected_demos: 3, total_analyses: 3, projection_complete: true },
    });

    await commands.listPlayers({
      search: 'FalleN', page: 2, page_size: 24, sort: 'adr', direction: 'desc',
    });

    expect(invokeMock).toHaveBeenCalledWith('desktop_call', {
      call: {
        method: 'get',
        path: '/players?search=FalleN&page=2&page_size=24&sort=adr&direction=desc',
      },
    });
  });

  it('rejects the retired runtime-scan player directory response', async () => {
    invokeMock.mockResolvedValue({
      items: [], total: 0, page: 1, page_size: 24, scanned_demos: 3, scan_complete: true,
    });

    await expect(commands.listPlayers({
      page: 1, page_size: 24, sort: 'player', direction: 'asc',
    })).rejects.toThrow(/current contract/i);
  });

  it('rejects a profile response for a different requested player', async () => {
    invokeMock.mockResolvedValue({
      player: playerDirectoryItem('76561198000000002'),
      coverage: { projected_demos: 1, total_analyses: 1, projection_complete: true },
    });

    await expect(commands.getPlayer('76561198000000001')).rejects.toThrow(/requested exact player/i);
  });

  it('requests one ordered explicit player comparison', async () => {
    invokeMock.mockResolvedValue({
      players: [
        playerDirectoryItem('76561198000000001'),
        playerDirectoryItem('76561198000000002'),
      ],
      coverage: { projected_demos: 3, total_analyses: 3, projection_complete: true },
    });
    const controller = new AbortController();

    await commands.comparePlayers(
      '76561198000000001',
      '76561198000000002',
      controller.signal,
    );

    expect(invokeMock).toHaveBeenCalledWith('desktop_call', {
      call: {
        method: 'get',
        path: '/players/compare?left=76561198000000001&right=76561198000000002',
      },
    });
  });

  it('rejects a comparison response whose tuple does not match the requested order', async () => {
    invokeMock.mockResolvedValue({
      players: [
        playerDirectoryItem('76561198000000002'),
        playerDirectoryItem('76561198000000001'),
      ],
      coverage: { projected_demos: 1, total_analyses: 1, projection_complete: true },
    });

    await expect(commands.comparePlayers(
      '76561198000000001',
      '76561198000000002',
    )).rejects.toThrow(/requested exact players/i);
  });

  it('requests one exact player match page with explicit paging', async () => {
    invokeMock.mockResolvedValue({
      steam_id: '76561198000000001',
      items: [], total: 0, page: 2, page_size: 20,
      coverage: { projected_demos: 3, total_analyses: 3, projection_complete: true },
    });
    const controller = new AbortController();

    await commands.listPlayerMatches(
      '76561198000000001',
      { page: 2, page_size: 20 },
      controller.signal,
    );

    expect(invokeMock).toHaveBeenCalledWith('desktop_call', {
      call: {
        method: 'get',
        path: '/players/76561198000000001/matches?page=2&page_size=20',
      },
    });
  });

  it('requests one exact player map page with explicit paging', async () => {
    invokeMock.mockResolvedValue({
      steam_id: '76561198000000001',
      items: [], total: 0, page: 2, page_size: 20,
      coverage: { projected_demos: 3, total_analyses: 3, projection_complete: true },
    });
    const controller = new AbortController();

    await commands.listPlayerMaps(
      '76561198000000001',
      { page: 2, page_size: 20 },
      controller.signal,
    );

    expect(invokeMock).toHaveBeenCalledWith('desktop_call', {
      call: {
        method: 'get',
        path: '/players/76561198000000001/maps?page=2&page_size=20',
      },
    });
  });

  it('requests an exact map-scoped player heatmap and binds the response identity', async () => {
    invokeMock.mockResolvedValue({
      steam_id: '76561198000000001',
      map_name: 'de_mirage',
      points: [],
      total: 0,
      maximum_points: 5000,
      complete: true,
      coverage: { projected_demos: 3, total_analyses: 3, projection_complete: true },
    });
    const controller = new AbortController();

    await commands.getPlayerHeatmap(
      '76561198000000001',
      { map: 'de_mirage', kind: 'all' },
      controller.signal,
    );

    expect(invokeMock).toHaveBeenCalledWith('desktop_call', {
      call: {
        method: 'get',
        path: '/players/76561198000000001/heatmap?map=de_mirage&kind=all',
      },
    });

    invokeMock.mockResolvedValue({
      steam_id: '76561198000000001',
      map_name: 'de_anubis',
      points: [],
      total: 0,
      maximum_points: 5000,
      complete: true,
      coverage: { projected_demos: 3, total_analyses: 3, projection_complete: true },
    });
    await expect(commands.getPlayerHeatmap(
      '76561198000000001',
      { map: 'de_mirage', kind: 'kills' },
    )).rejects.toThrow(/requested exact map/i);
  });

  it('rejects a player match page bound to a different Steam identity', async () => {
    invokeMock.mockResolvedValue({
      steam_id: '76561198000000002',
      items: [], total: 0, page: 1, page_size: 20,
      coverage: { projected_demos: 3, total_analyses: 3, projection_complete: true },
    });

    await expect(commands.listPlayerMatches(
      '76561198000000001',
      { page: 1, page_size: 20 },
    )).rejects.toThrow(/requested exact player/i);
  });

  it('rejects player matches that substitute an import timestamp for the match date', async () => {
    invokeMock.mockResolvedValue({
      steam_id: '76561198000000001',
      items: [{
        demo_id: '23d5a6ee-23a4-43b7-8654-b48e1989e231',
        demo_name: 'Major Mirage',
        map_name: 'de_mirage',
        played_at: '2026-08-13T18:31:55Z',
        team: 'A',
        kills: 9,
        deaths: 14,
        assists: 6,
        headshots: 4,
        damage: 1_638,
        adr: 78,
        kill_death_ratio: 0.64,
      }],
      total: 1,
      page: 1,
      page_size: 20,
      scanned_demos: 1,
      scan_complete: true,
    });

    await expect(commands.listPlayerMatches(
      '76561198000000001',
      { page: 1, page_size: 20 },
    )).rejects.toThrow(/current contract/i);
  });
});
