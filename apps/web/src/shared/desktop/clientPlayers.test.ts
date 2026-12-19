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

  it('reads one exact player profile', async () => {
    const profile = {
      player: playerDirectoryItem('76561198000000001'),
      coverage: { projected_demos: 1, total_analyses: 1, projection_complete: true },
    };
    invokeMock.mockResolvedValue(profile);

    await expect(commands.getPlayer('76561198000000001')).resolves.toEqual(profile);
    expect(invokeMock).toHaveBeenCalledWith('desktop_call', {
      call: {
        method: 'get',
        path: '/players/76561198000000001',
      },
    });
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

  it('requests an exact map-scoped player heatmap', async () => {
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
  });
});
