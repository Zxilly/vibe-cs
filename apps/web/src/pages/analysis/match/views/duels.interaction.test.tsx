/*
 * `interaction` project — 对位.
 *
 * Two things are pinned here that no markup test can see: a matrix cell is a
 * *pair* selection whose row half lands in the address, and 定位 leaves for the
 * replay view carrying the round and the tick — which is the only reason the
 * opening-duel table is worth having.
 */

import { fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';

import type { DesktopClient } from '../../../../data/desktopClient';
import { stubMatchMedia, type MatchMediaStub } from '../../../../design/layout/collapse.testing';
import { DEMO } from '../test/fixtures';
import { renderWorkspace } from '../test/renderWorkspace';
import { ANALYSIS, BARE_ANALYSIS, DEMO_ID } from './test/rosterFixtures';

let media: MatchMediaStub | null = null;

afterEach(() => {
  media?.restore();
  media = null;
});

const UNFOLDED_PX = 1700;

function open(query = '', analysis = ANALYSIS) {
  media = stubMatchMedia(UNFOLDED_PX);
  return renderWorkspace({
    url: `/match/${DEMO_ID}?view=duels${query}`,
    client: {
      getDemo: vi.fn(() => Promise.resolve(DEMO)),
      getAnalysis: vi.fn(() => Promise.resolve(analysis)),
    } satisfies Partial<DesktopClient>,
  });
}

function address(): string {
  return document.querySelector('[data-address]')?.textContent ?? '';
}

async function cell(killer: string, victim: string): Promise<HTMLElement> {
  return await waitFor(() => {
    const found = document.querySelector(`[data-duel-cell="${killer}>${victim}"]`);
    expect(found).not.toBeNull();
    return found as HTMLElement;
  });
}

describe('the matrix is a pair selector', () => {
  it('writes the row player into the address when a cell is picked', async () => {
    open();
    fireEvent.click(await cell('Kael', 'Sable'));

    await waitFor(() => {
      expect(address()).toContain('player=kael');
    });
    expect(address()).toContain('view=duels');
  });

  it('opens that pair’s exchanges under the grid', async () => {
    open();
    fireEvent.click(await cell('Kael', 'Sable'));

    const pair = await waitFor(() => {
      const found = document.querySelector('[data-duel-pair]');
      expect(found).not.toBeNull();
      return found as HTMLElement;
    });
    expect(pair.textContent).toContain('Kael');
    expect(pair.textContent).toContain('Sable');
    // Both of Kael's kills on Sable, and nothing from the other pairs.
    expect(pair.querySelectorAll('li')).toHaveLength(2);
  });

  it('shows the whole matchup list when only the row is picked', async () => {
    open();
    const row = await waitFor(() => {
      const found = document.querySelector('[data-row-id="kael"]');
      expect(found).not.toBeNull();
      return found as HTMLElement;
    });
    fireEvent.click(row);

    await waitFor(() => {
      expect(document.querySelectorAll('[data-duel-opponent]')).toHaveLength(2);
    });
    expect(address()).toContain('player=kael');
    expect(document.querySelector('[data-duel-pair]')).toBeNull();
  });

  it('drops the opponent when the row player changes', async () => {
    open();
    fireEvent.click(await cell('Kael', 'Sable'));
    await waitFor(() => {
      expect(document.querySelector('[data-duel-pair]')).not.toBeNull();
    });

    fireEvent.click(document.querySelector('[data-row-id="rhea"]') as HTMLElement);
    await waitFor(() => {
      expect(address()).toContain('player=rhea');
    });
    expect(document.querySelector('[data-duel-pair]')).toBeNull();
  });

  it('follows the focused player’s side, so the row axis is their half', async () => {
    open('&player=sable');
    await waitFor(() => {
      expect(document.querySelector('[data-row-id="sable"]')).not.toBeNull();
    });
    expect(document.querySelector('[data-row-id="kael"]')).toBeNull();
  });
});

describe('the Inspector follows the same address', () => {
  it('sums only the measured matchup fields', async () => {
    open('&player=kael');
    expect(await screen.findByText('选中：Kael')).toBeTruthy();
    const summary = document.querySelector('[data-duel-summary="kael"]');
    expect(summary).not.toBeNull();
    expect(summary?.textContent).toContain('对位击杀');
  });

  it('focuses the strongest matrix pair without writing the address', async () => {
    open();
    await waitFor(() => {
      expect(document.querySelector('[data-duel-cell][aria-pressed="true"]')).not.toBeNull();
      expect(document.querySelector('[data-duel-pair]')).not.toBeNull();
    });
    expect(address()).not.toContain('player=');
  });
});

describe('首杀对决', () => {
  it('swaps the whole board and lists one row per round', async () => {
    open();
    fireEvent.click(await screen.findByRole('radio', { name: '首杀对决' }));

    await waitFor(() => {
      expect(document.querySelector('[data-row-id="2"]')).not.toBeNull();
    });
    expect(document.querySelectorAll('[data-row-id]')).toHaveLength(2);
    expect(document.querySelector('[data-duel-cell]')).toBeNull();
  });

  it('selects the round and the tick from a row, without leaving the view', async () => {
    open();
    fireEvent.click(await screen.findByRole('radio', { name: '首杀对决' }));
    const row = await waitFor(() => {
      const found = document.querySelector('[data-row-id="2"]');
      expect(found).not.toBeNull();
      return found as HTMLElement;
    });

    fireEvent.click(row);
    await waitFor(() => {
      expect(address()).toContain('round=2');
    });
    expect(address()).toContain('tick=20100');
    expect(address()).toContain('view=duels');
  });

  it('定位 leaves for the replay view carrying the round and the tick', async () => {
    open();
    fireEvent.click(await screen.findByRole('radio', { name: '首杀对决' }));
    const locate = await screen.findAllByRole('button', { name: '定位' });

    fireEvent.click(locate[0] as HTMLElement);
    await waitFor(() => {
      expect(address()).toContain('view=replay');
    });
    const at = address();
    expect(at).toContain('round=2');
    expect(at).toContain('tick=20100');
    expect(at).toContain('player=');
  });

  it('collects a single opening kill straight into the target project with killer POV', async () => {
    media = stubMatchMedia(UNFOLDED_PX);
    const existing = {
      id: '00000000-0000-4000-8000-000000000001',
      name: '击杀集锦',
      revision: 1,
      document: {
        width: 1920,
        height: 1080,
        fps: 60,
        duration_seconds: 0,
        story_track_id: '00000000-0000-4000-8000-000000000002',
        tracks: [{
          id: '00000000-0000-4000-8000-000000000002',
          name: 'Story',
          kind: 'video' as const,
          order: 0,
          muted: false,
          solo: false,
          volume: 1,
          pan: 0,
          keyframes: [],
          locked: false,
          hidden: false,
          clips: [],
        }],
        markers: [],
        settings: { source_demo_ids: [], ripple_sequence_markers: false, use_media_proxies: false },
      },
      created_at: '2026-08-20T00:00:00Z',
      updated_at: '2026-08-20T00:00:00Z',
    };
    const applyProjectPatch = vi.fn((_patch: unknown) => Promise.resolve({
      project: { ...existing, revision: 2 },
      change_group: {
        id: 'cg-kill',
        project_id: existing.id,
        from_revision: 1,
        to_revision: 2,
        author: { kind: 'human' as const },
        status: 'completed' as const,
        summary: '加入击杀',
        reverts_change_group_id: null,
        operations: [],
        inverse_operations: [],
        created_at: '2026-08-20T00:00:00Z',
        completed_at: '2026-08-20T00:00:00Z',
      },
    }));
    renderWorkspace({
      url: `/match/${DEMO_ID}?view=duels&project=${existing.id}`,
      client: {
        getDemo: vi.fn(() => Promise.resolve(DEMO)),
        getAnalysis: vi.fn(() => Promise.resolve(ANALYSIS)),
        listProjects: () => Promise.resolve([existing]),
        applyProjectPatch,
      } satisfies Partial<DesktopClient>,
    });

    fireEvent.click(await screen.findByRole('radio', { name: '首杀对决' }));
    fireEvent.click(await screen.findByRole('button', { name: '把这次首杀加入作品' }));

    await waitFor(() => {
      expect(applyProjectPatch).toHaveBeenCalledTimes(1);
    });
    const serialized = JSON.stringify(applyProjectPatch.mock.calls[0]?.[0]);
    expect(serialized).toContain('"camera_style":"pov"');
    expect(serialized).toContain('"pre_roll_seconds":1.5');
    expect(serialized).toContain('"post_roll_seconds":1');
  });
});

describe('an analysis with no matchups', () => {
  it('states the service’s reason instead of drawing a grid of zeros', async () => {
    open('', BARE_ANALYSIS);

    expect(await screen.findByText('没有可用的对位数据')).toBeTruthy();
    expect(screen.getByText(/no identified attacker-target combat pairs/u)).toBeTruthy();
    expect(document.querySelector('[data-duel-cell]')).toBeNull();
  });

  it('offers the other segment as the recovery, and it says why it is empty too', async () => {
    open('', BARE_ANALYSIS);
    fireEvent.click(await screen.findByRole('button', { name: '改看首杀对决' }));

    expect(await screen.findByText('没有可归属的首杀')).toBeTruthy();
    expect(screen.getByText(/这份分析没有逐条击杀事件/u)).toBeTruthy();
  });
});
