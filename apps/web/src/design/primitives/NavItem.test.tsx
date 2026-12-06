import { fireEvent } from '@testing-library/react';
import { useState } from 'react';
import { describe, expect, it, vi } from 'vitest';

import { renderInteractive, renderMarkup } from '../../test/render';
import { NavItem, navItemVariants } from './NavItem';

describe('NavItem markup', () => {
  it('renders an expanded rail row by default with identical geometry for buttons and links', () => {
    const buttonHtml = renderMarkup(<NavItem>工作台</NavItem>);
    const linkHtml = renderMarkup(
      <NavItem asChild>
        <a href="/library">资料库</a>
      </NavItem>,
    );

    expect(buttonHtml).toMatch(/^<button /u);
    expect(buttonHtml).toContain('type="button"');
    expect(buttonHtml).toContain('h-[var(--h-nav-item)]');
    expect(buttonHtml).toContain('w-full');
    expect(buttonHtml).toContain('gap-3');
    expect(buttonHtml).toContain('px-3');
    expect(buttonHtml).toContain('text-base');
    expect(buttonHtml).toContain('text-neutral-800');
    expect(buttonHtml).toContain('hover:bg-action-hover');

    expect(linkHtml).toMatch(/^<a /u);
    expect(linkHtml).toContain('href="/library"');
    expect(linkHtml).not.toContain('type="button"');
    expect(linkHtml).toContain('h-[var(--h-nav-item)]');
    expect(linkHtml).toContain('px-3');
    expect(linkHtml).toContain('gap-3');
    expect(linkHtml).toContain('text-base');
  });

  it('supports muted rail actions without altering height, padding, gap, or text size', () => {
    const html = renderMarkup(
      <NavItem layout="rail" tone="muted">
        收起侧栏
      </NavItem>,
    );

    expect(html).toContain('h-[var(--h-nav-item)]');
    expect(html).toContain('w-full');
    expect(html).toContain('px-3');
    expect(html).toContain('gap-3');
    expect(html).toContain('text-base');
    expect(html).toContain('text-neutral-600');
    expect(html).toContain('hover:text-text');
    expect(html).not.toContain('text-neutral-800');
  });

  it('renders collapsed rail-icon cells and active indicators for rail and subnav layouts', () => {
    const railIcon = renderMarkup(
      <NavItem layout="rail-icon" active aria-label="工作台" />,
    );
    expect(railIcon).toContain('size-[var(--h-ctl-md)]');
    expect(railIcon).toContain('bg-accent-100');
    expect(railIcon).toContain('text-accent-800');
    expect(railIcon).toContain('shadow-[inset_2px_0_0_var(--color-accent)]');
    expect(railIcon).toContain('aria-current="page"');

    const subnavRail = renderMarkup(
      <NavItem layout="subnav-rail" active>
        概览
      </NavItem>,
    );
    expect(subnavRail).toContain('h-[var(--h-row-compact)]');
    expect(subnavRail).toContain('px-5');
    expect(subnavRail).toContain('font-medium');
    expect(subnavRail).toContain('shadow-[inset_2px_0_0_var(--color-accent)]');

    const subnavTab = renderMarkup(
      <NavItem layout="subnav-tab" active>
        概览
      </NavItem>,
    );
    expect(subnavTab).toContain('h-[var(--h-nav-item)]');
    expect(subnavTab).toContain('text-sm');
    expect(subnavTab).toContain('text-accent-700');
    expect(subnavTab).toContain('shadow-[inset_0_-2px_0_var(--color-accent)]');
  });

  it('exposes disabledReason via tooltip wrapper and accessible description', () => {
    const html = renderMarkup(
      <NavItem disabled disabledReason="窗口宽度不足 1100px，侧栏保持为图标条">
        展开侧栏
      </NavItem>,
    );

    expect(html).toMatch(/<span tabindex="0"[^>]*class="[^"]*\bw-full\b[^"]*\bcursor-not-allowed\b[^"]*"/u);
    expect(html).toContain('disabled:pointer-events-none');
    expect(html).toMatch(/aria-describedby="([^"]+)"/u);
    expect(html).toContain('暂时不能执行：窗口宽度不足 1100px，侧栏保持为图标条');
  });

  it('marks asChild links with aria-disabled rather than HTML disabled', () => {
    const html = renderMarkup(
      <NavItem asChild disabled>
        <a href="/disabled">不可用</a>
      </NavItem>,
    );
    expect(html).toContain('aria-disabled="true"');
    expect(html).not.toContain('disabled=""');
  });

  it('uses only approved design tokens without bare hex colours', () => {
    const classes = [
      navItemVariants({ layout: 'rail', active: false, tone: 'default' }),
      navItemVariants({ layout: 'rail', active: false, tone: 'muted' }),
      navItemVariants({ layout: 'rail', active: true }),
      navItemVariants({ layout: 'rail-icon', active: true }),
      navItemVariants({ layout: 'subnav-rail', active: true }),
      navItemVariants({ layout: 'subnav-tab', active: true }),
    ].join(' ');
    expect(classes).not.toMatch(/#[0-9a-f]{3,8}/iu);
  });
});

describe('NavItem interaction', () => {
  it('fires onClick when enabled and blocks it while disabled with a reason', () => {
    const onClick = vi.fn();
    function Toggleable() {
      const [disabled, setDisabled] = useState(true);
      return (
        <>
          <button type="button" onClick={() => setDisabled((v) => !v)}>
            切换
          </button>
          <NavItem
            layout="rail"
            tone="muted"
            disabled={disabled}
            disabledReason={disabled ? '窗口过窄' : undefined}
            onClick={onClick}
          >
            收起侧栏
          </NavItem>
        </>
      );
    }

    const { getByRole } = renderInteractive(<Toggleable />);
    const navButton = getByRole('button', { name: '收起侧栏' });
    fireEvent.click(navButton);
    expect(onClick).not.toHaveBeenCalled();
    expect(navButton.getAttribute('aria-describedby')).not.toBeNull();

    fireEvent.click(getByRole('button', { name: '切换' }));
    expect(getByRole('button', { name: '收起侧栏' })).toBe(navButton);
    expect(navButton.getAttribute('aria-describedby')).toBeNull();

    fireEvent.click(navButton);
    expect(onClick).toHaveBeenCalledTimes(1);
  });
});
