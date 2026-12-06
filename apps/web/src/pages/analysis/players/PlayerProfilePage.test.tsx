/*
 * `markup` project — the /players/:playerId frame.
 *
 * The route parameter is the page's contract with the address bar (§7) and it
 * has to be visible even before the profile loads: 「资料库 › 玩家档案」 is the
 * crumb, and the id is the only thing the route itself knows.
 */

import { MemoryRouter, Route, Routes } from 'react-router-dom';
import { describe, expect, it } from 'vitest';

import { DesktopClientProvider, type DesktopClient } from '../../../data/desktopClient';
import { renderMarkup } from '../../../test/render';
import { PlayerProfilePage } from './PlayerProfilePage';

const pending: Partial<DesktopClient> = {
  getPlayer: () => new Promise(() => undefined),
  listPlayerMatches: () => new Promise(() => undefined),
  listPlayerMaps: () => new Promise(() => undefined),
  getPlayerHeatmap: () => new Promise(() => undefined),
};

function at(url: string): string {
  return renderMarkup(
    <DesktopClientProvider client={pending as DesktopClient}>
      <MemoryRouter initialEntries={[url]}>
        <Routes>
          <Route path="/players/:playerId" element={<PlayerProfilePage />} />
        </Routes>
      </MemoryRouter>
    </DesktopClientProvider>,
  );
}

describe('the page frame', () => {
  const html = at('/players/kael');

  it('is a Page with a Toolbar and loading skeleton while profile is pending', () => {
    expect(html).toContain('data-page=');
    expect(html).toContain('data-page-toolbar');
    expect(html).toContain('skeleton-shimmer');
  });

  it('provides a back link to the player directory', () => {
    expect(html).toContain('href="/players"');
    expect(html).toContain('选手目录');
  });

  it('lays out the trend column and the map column', () => {
    expect(html).toContain('data-player-trend');
    expect(html).toContain('data-player-maps');
    expect(html).toContain('正在读取地图统计');
    expect(html).toContain('data-player-recent');
  });

  it('does not reserve a panel for an unsupported statistic', () => {
    expect(html).not.toContain('段位历史不可用');
  });

  it('takes the scroll boundary over — each column scrolls on its own', () => {
    expect(html).not.toMatch(/data-page-body="true" class="[^"]*overflow-auto/u);
  });
});

describe('the §7 query parameters', () => {
  it('selects the trend metric', () => {
    expect(at('/players/kael?metric=adr')).toContain('data-player-trend="adr"');
    expect(at('/players/kael')).toContain('data-player-trend="kd"');
    expect(at('/players/kael?metric=nonsense')).toContain('data-player-trend="kd"');
  });

  it('selects the heat-map subject and the map', () => {
    expect(at('/players/kael?map=de_nuke')).toContain('data-player-heatmap="de_nuke"');
  });
});
