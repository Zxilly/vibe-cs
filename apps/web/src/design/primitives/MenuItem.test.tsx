import { fireEvent } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import { renderInteractive, renderMarkup } from '../../test/render';
import {
  MenuItem,
  menuItemVariants,
  menuSeparatorClass,
  menuSurfaceVariants,
} from './MenuItem';

describe('MenuItem & menu surface primitives', () => {
  it('builds the shared menu surface container and separator classes', () => {
    const surface = menuSurfaceVariants();
    expect(surface).toContain('rounded-md');
    expect(surface).toContain('border-divider');
    expect(surface).toContain('bg-bg');
    expect(surface).toContain('py-1');
    expect(surface).toContain('shadow-[var(--shadow-md)]');

    expect(menuSurfaceVariants({ width: 'subnav' })).toContain('min-w-[var(--w-subnav)]');
    expect(menuSeparatorClass).toContain('bg-divider');
    expect(menuSeparatorClass).toContain('h-px');
  });

  it('renders default and compact menu rows with consistent highlight and disabled rules', () => {
    const defaultHtml = renderMarkup(<MenuItem>打开详情</MenuItem>);
    expect(defaultHtml).toMatch(/^<button /u);
    expect(defaultHtml).toContain('type="button"');
    expect(defaultHtml).toContain('h-[var(--h-row-compact)]');
    expect(defaultHtml).toContain('px-4');
    expect(defaultHtml).toContain('gap-3');
    expect(defaultHtml).toContain('text-sm');
    expect(defaultHtml).toContain('data-[highlighted]:bg-accent-100');
    expect(defaultHtml).not.toContain('data-tone=');

    const compactHtml = renderMarkup(<MenuItem size="compact">切分片段</MenuItem>);
    expect(compactHtml).toContain('h-7');
    expect(compactHtml).toContain('px-2.5');
    expect(compactHtml).toContain('gap-2');
    expect(compactHtml).toContain('text-xs');
  });

  it('paints destructive items in the fail palette and marks data-tone', () => {
    const html = renderMarkup(<MenuItem tone="destructive">删除片段</MenuItem>);

    expect(html).toContain('data-tone="destructive"');
    expect(html).toContain('text-fail-text');
    expect(html).toContain('hover:bg-fail-surface');
    expect(html).toContain('data-[highlighted]:bg-fail-surface');
    expect(html).not.toContain('data-[highlighted]:bg-accent-100');
  });

  it('supports active selection styling and Radix Slot asChild composition', () => {
    const activeHtml = renderMarkup(<MenuItem active>当前视图</MenuItem>);
    expect(activeHtml).toContain('bg-accent-100');
    expect(activeHtml).toContain('text-accent-800');

    const slotHtml = renderMarkup(
      <MenuItem asChild size="compact">
        <div role="option" aria-selected="true">
          命令面板条目
        </div>
      </MenuItem>,
    );
    expect(slotHtml).toMatch(/^<div /u);
    expect(slotHtml).toContain('role="option"');
    expect(slotHtml).not.toContain('type="button"');
    expect(slotHtml).toContain('h-7');
    expect(slotHtml).toContain('px-2.5');
  });

  it('invokes onClick when enabled and ignores clicks while disabled', () => {
    const onSelect = vi.fn();
    const { getByRole } = renderInteractive(
      <div>
        <MenuItem onClick={onSelect}>重命名</MenuItem>
        <MenuItem disabled onClick={onSelect}>
          不可用操作
        </MenuItem>
      </div>,
    );

    fireEvent.click(getByRole('button', { name: '重命名' }));
    fireEvent.click(getByRole('button', { name: '不可用操作' }));
    expect(onSelect).toHaveBeenCalledTimes(1);
  });

  it('uses only approved design tokens without bare hex colours', () => {
    const all = [
      menuSurfaceVariants(),
      menuSeparatorClass,
      menuItemVariants({ tone: 'default', size: 'default' }),
      menuItemVariants({ tone: 'destructive', size: 'compact' }),
    ].join(' ');
    expect(all).not.toMatch(/#[0-9a-f]{3,8}/iu);
  });
});
