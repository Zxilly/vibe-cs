import { describe, expect, it } from 'vitest';

import { renderMarkup } from '../../test/render';
import { Surface, surfaceVariants } from './Surface';

describe('Surface primitive', () => {
  it('renders a default bordered card surface on --color-bg', () => {
    const html = renderMarkup(<Surface>内容</Surface>);

    expect(html).toMatch(/^<div /u);
    expect(html).toContain('rounded-lg');
    expect(html).toContain('border');
    expect(html).toContain('border-divider');
    expect(html).toContain('bg-bg');
  });

  it('supports subtle and chrome surface tones', () => {
    const subtle = renderMarkup(<Surface tone="subtle">次级面板</Surface>);
    expect(subtle).toContain('bg-surface');
    expect(subtle).toContain('border-divider');

    const chrome = renderMarkup(<Surface tone="chrome">壳层容器</Surface>);
    expect(chrome).toContain('bg-surface-chrome');
    expect(chrome).toContain('border-divider');
  });

  it('applies interactive hover feedback and selected accent tokens cleanly', () => {
    const interactive = renderMarkup(<Surface interactive>可点击卡片</Surface>);
    expect(interactive).toContain('cursor-pointer');
    expect(interactive).toContain('transition-colors');
    expect(interactive).toContain('hover:bg-action-hover');

    const selected = renderMarkup(<Surface selected>已选中卡片</Surface>);
    expect(selected).toContain('border-accent');
    expect(selected).toContain('bg-accent-100');
    expect(selected).not.toContain('border-divider');
    expect(selected).not.toContain('bg-bg');
  });

  it('maps padding steps onto the approved spacing scale', () => {
    expect(renderMarkup(<Surface padding="none">a</Surface>)).not.toMatch(/\bp-\d/u);
    expect(renderMarkup(<Surface padding="sm">a</Surface>)).toContain('p-3');
    expect(renderMarkup(<Surface padding="md">a</Surface>)).toContain('p-4');
    expect(renderMarkup(<Surface padding="lg">a</Surface>)).toContain('p-6');
  });

  it('supports Radix Slot asChild composition for semantic containers', () => {
    const html = renderMarkup(
      <Surface asChild tone="subtle" padding="md" className="gap-3">
        <article data-card="demo">Demo 卡片</article>
      </Surface>,
    );

    expect(html).toMatch(/^<article /u);
    expect(html).toContain('data-card="demo"');
    expect(html).toContain('bg-surface');
    expect(html).toContain('p-4');
    expect(html).toContain('gap-3');
  });

  it('uses only approved design tokens without bare hex colours', () => {
    const all = [
      surfaceVariants({ tone: 'default' }),
      surfaceVariants({ tone: 'subtle', interactive: true }),
      surfaceVariants({ tone: 'chrome', selected: true, padding: 'lg' }),
    ].join(' ');
    expect(all).not.toMatch(/#[0-9a-f]{3,8}/iu);
  });
});
