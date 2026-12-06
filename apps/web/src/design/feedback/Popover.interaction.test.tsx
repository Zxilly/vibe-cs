import { act, fireEvent, waitFor } from '@testing-library/react';
import { describe, expect, it } from 'vitest';

import { renderInteractive } from '../../test/render';
import { Popover } from './Popover';

function Bar() {
  return (
    <main aria-label="工作区">
      <header data-bar="">
        <Popover label="比赛信息" data-details="" trigger={<button type="button">比赛信息</button>}>
          <p>Mirage · 24 回合</p>
          <button type="button">Kael</button>
        </Popover>
      </header>
      <nav aria-label="视图">
        <button type="button">回放</button>
      </nav>
    </main>
  );
}

describe('Popover', () => {
  it('opens on click as a named panel the trigger points at', () => {
    const { getByRole } = renderInteractive(<Bar />);
    const trigger = getByRole('button', { name: '比赛信息' });
    expect(trigger.getAttribute('aria-expanded')).toBe('false');

    fireEvent.click(trigger);

    const panel = getByRole('dialog', { name: '比赛信息' });
    expect(trigger.getAttribute('aria-expanded')).toBe('true');
    expect(trigger.getAttribute('aria-controls')).toBe(panel.id);
    expect(trigger.getAttribute('data-state')).toBe('open');
    expect(panel.hasAttribute('data-details')).toBe(true);
    expect(panel.textContent).toContain('Mirage');
  });

  it('renders outside the page flow and leaves the page live under it', () => {
    const { container, getByRole } = renderInteractive(<Bar />);

    fireEvent.click(getByRole('button', { name: '比赛信息' }));

    const panel = getByRole('dialog', { name: '比赛信息' });
    // Portaled: nothing inside the bar, or after it, gained a node.
    expect(container.contains(panel)).toBe(false);
    expect(container.querySelector('[data-bar]')?.children).toHaveLength(1);
    // Non-modal: no pointer block and nothing hidden from assistive technology.
    expect(document.body.style.pointerEvents).not.toBe('none');
    expect(getByRole('navigation', { name: '视图' })).toBeTruthy();
  });

  it('sizes itself from a width token and the space Radix measures', () => {
    const { getByRole } = renderInteractive(<Bar />);

    fireEvent.click(getByRole('button', { name: '比赛信息' }));

    const panel = getByRole('dialog', { name: '比赛信息' });
    expect(panel.className).toContain('z-[52]');
    expect(panel.className).toContain('w-[var(--w-panel)]');
    expect(panel.className).toContain('max-h-[var(--radix-popover-content-available-height)]');
    expect(panel.className).toContain('max-w-[var(--radix-popover-content-available-width)]');
    expect(panel.className).toContain('overflow-y-auto');
  });

  it('closes on Escape and returns focus to its trigger', async () => {
    const { getByRole, queryByRole } = renderInteractive(<Bar />);
    const trigger = getByRole('button', { name: '比赛信息' });
    trigger.focus();
    fireEvent.click(trigger);

    const panel = getByRole('dialog', { name: '比赛信息' });
    await waitFor(() => {
      expect(panel.contains(document.activeElement)).toBe(true);
    });

    fireEvent.keyDown(panel, { key: 'Escape' });

    expect(queryByRole('dialog', { name: '比赛信息' })).toBeNull();
    expect(trigger.getAttribute('aria-expanded')).toBe('false');
    await waitFor(() => {
      expect(document.activeElement).toBe(trigger);
    });
  });

  it('closes on a press outside it', async () => {
    const { getByRole, queryByRole } = renderInteractive(<Bar />);

    fireEvent.click(getByRole('button', { name: '比赛信息' }));
    expect(getByRole('dialog', { name: '比赛信息' })).toBeTruthy();
    // Radix arms its outside-press listener a task after the panel mounts, so
    // the press that opened it cannot also close it.
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });

    // A primary press outside dismisses on its click, not on the press, so a
    // drag that starts outside does not close the panel half-way.
    const nav = getByRole('navigation', { name: '视图' });
    fireEvent.pointerDown(nav, { button: 0 });
    fireEvent.click(nav);
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });

    expect(queryByRole('dialog', { name: '比赛信息' })).toBeNull();
  });

  it('keeps Tab inside the panel, looping between its controls', async () => {
    const { getByRole } = renderInteractive(
      <Popover label="图层" trigger={<button type="button">图层</button>}>
        <button type="button">选手位置</button>
        <button type="button">移动路线</button>
      </Popover>,
    );

    fireEvent.click(getByRole('button', { name: '图层' }));
    const panel = getByRole('dialog', { name: '图层' });
    const first = getByRole('button', { name: '选手位置' });
    const last = getByRole('button', { name: '移动路线' });
    await waitFor(() => {
      expect(document.activeElement).toBe(first);
    });

    act(() => {
      last.focus();
    });
    fireEvent.keyDown(last, { key: 'Tab' });
    expect(document.activeElement).toBe(first);
    fireEvent.keyDown(first, { key: 'Tab', shiftKey: true });
    expect(document.activeElement).toBe(last);
    expect(getByRole('dialog', { name: '图层' })).toBe(panel);
  });

  it('closes when focus is moved out of it by a click or a script', async () => {
    const { getByRole, queryByRole } = renderInteractive(<Bar />);

    fireEvent.click(getByRole('button', { name: '比赛信息' }));
    const panel = getByRole('dialog', { name: '比赛信息' });
    await waitFor(() => {
      expect(panel.contains(document.activeElement)).toBe(true);
    });

    const outside = getByRole('button', { name: '回放' });
    act(() => {
      outside.focus();
    });

    expect(queryByRole('dialog', { name: '比赛信息' })).toBeNull();
    expect(document.activeElement).toBe(outside);
  });

  it('closes again from its trigger', () => {
    const { getByRole, queryByRole } = renderInteractive(<Bar />);
    const trigger = getByRole('button', { name: '比赛信息' });

    fireEvent.click(trigger);
    fireEvent.click(trigger);

    expect(queryByRole('dialog', { name: '比赛信息' })).toBeNull();
  });
});
