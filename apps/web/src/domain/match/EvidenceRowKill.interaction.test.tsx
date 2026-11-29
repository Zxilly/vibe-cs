import { describe, expect, it } from 'vitest';

import { renderInteractive } from '../../test/render';
import { GameIconsProvider, type HudIcon } from '../hud/GameIcon';
import { EvidenceRow } from './EvidenceRow';
import { EVIDENCE } from './matchFixtures.testing';

const icons = (...names: string[]) => new Map<string, HudIcon>(names.map((name) => [name, { url: `blob:${name}`, ratio: 2 }]));

const KILL = {
  ...EVIDENCE,
  weapon: 'Desert Eagle',
  description: undefined,
  kill: { weapon: 'deagle', marks: ['headshot', 'smoke'] as const },
};

const drawn = (container: HTMLElement) => [...container.querySelectorAll('[data-kill-feed] [data-game-icon]')]
  .map((icon) => icon.getAttribute('aria-label'));

describe('a kill drawn as the game draws it', () => {
  it('keeps the death glyph, so a death never reads as a kill', () => {
    const { container } = renderInteractive(
      <GameIconsProvider value={icons('equipment/deagle', 'deathnotice/smoke_kill', 'deathnotice/icon_headshot')}>
        <EvidenceRow evidence={{ ...KILL, kind: 'death' }} />
      </GameIconsProvider>,
    );

    expect(drawn(container)).toHaveLength(3);
    expect(container.querySelector('[data-evidence-badge]')).not.toBeNull();
  });

  it('puts the weapon and its marks between the names, in the game order', () => {
    const { container } = renderInteractive(
      <GameIconsProvider value={icons('equipment/deagle', 'deathnotice/smoke_kill', 'deathnotice/icon_headshot')}>
        <EvidenceRow evidence={KILL} />
      </GameIconsProvider>,
    );

    expect(drawn(container)).toEqual(['Desert Eagle', '穿烟', '爆头']);
    expect(container.querySelector('[data-evidence-badge]')).toBeNull();
    expect(container.textContent).not.toContain('Desert Eagle');
    expect(container.textContent).not.toContain('穿烟 · 爆头');
  });

  it('writes the kill out unless every icon it needs is installed', () => {
    for (const available of [icons(), icons('equipment/deagle', 'deathnotice/icon_headshot')]) {
      const { container, unmount } = renderInteractive(
        <GameIconsProvider value={available}><EvidenceRow evidence={KILL} /></GameIconsProvider>,
      );

      expect(drawn(container)).toEqual([]);
      expect(container.textContent).toContain('Desert Eagle');
      expect(container.textContent).toContain('穿烟 · 爆头');
      unmount();
    }
  });
});
