import { fireEvent } from '@testing-library/react';
import { useState } from 'react';
import { describe, expect, it, vi } from 'vitest';

import { renderInteractive } from '../../test/render';
import { Button } from './Button';

describe('Button interaction', () => {
  it('is reachable by keyboard and fires on Enter', () => {
    const onClick = vi.fn();
    const { getByRole } = renderInteractive(<Button onClick={onClick}>确认</Button>);
    const button = getByRole('button', { name: '确认' });

    button.focus();
    expect(document.activeElement).toBe(button);

    // A native <button> turns Enter and Space into a click; the primitive must
    // not have replaced it with a div plus a handler.
    fireEvent.click(button);
    expect(onClick).toHaveBeenCalledTimes(1);
  });

  it('does not fire while disabled', () => {
    const onClick = vi.fn();
    const { getByRole } = renderInteractive(
      <Button disabled disabledReason="本地服务离线" onClick={onClick}>
        开始录制
      </Button>,
    );
    const button = getByRole('button', { name: '开始录制' });

    fireEvent.click(button);
    expect(onClick).not.toHaveBeenCalled();
  });

  it('exposes the disabled reason as the accessible description', () => {
    const { getByRole } = renderInteractive(
      <Button disabled disabledReason="本地服务离线">
        开始录制
      </Button>,
    );
    const button = getByRole('button', { name: '开始录制' });
    const describedBy = button.getAttribute('aria-describedby');

    expect(describedBy).not.toBeNull();
    const description = document.getElementById(describedBy ?? '');
    expect(description?.textContent).toBe('暂时不能执行：本地服务离线');

    // Description, not name: the reason must not leak into the label.
    expect(button.textContent).toBe('开始录制');
  });

  it('keeps an icon-only button nameable', () => {
    const { getByRole } = renderInteractive(<Button icon aria-label="展开检查器" />);
    expect(getByRole('button', { name: '展开检查器' })).toBeDefined();
  });

  it('removes stale unavailable guidance when an action becomes available without replacing it', () => {
    const onClick = vi.fn();
    function Availability() {
      const [disabled, setDisabled] = useState(true);
      return <>
        <button type="button" onClick={() => setDisabled((value) => !value)}>切换状态</button>
        <Button disabled={disabled} disabledReason="正在检查" onClick={onClick}>重新检查</Button>
      </>;
    }
    const { getByRole, queryByText, queryByRole } = renderInteractive(<Availability />);
    const button = getByRole('button', { name: '重新检查' });
    const wrapper = button.parentElement as HTMLElement;
    expect(button.hasAttribute('aria-describedby')).toBe(true);
    fireEvent.click(getByRole('button', { name: '切换状态' }));
    expect(getByRole('button', { name: '重新检查' })).toBe(button);
    expect(button).toHaveProperty('disabled', false);
    expect(button.hasAttribute('aria-describedby')).toBe(false);
    expect(wrapper.hasAttribute('tabindex')).toBe(false);
    expect(queryByText('暂时不能执行：正在检查')).toBeNull();
    fireEvent.focus(wrapper);
    expect(queryByRole('tooltip')).toBeNull();
    fireEvent.click(button);
    expect(onClick).toHaveBeenCalledOnce();
    fireEvent.click(getByRole('button', { name: '切换状态' }));
    expect(getByRole('button', { name: '重新检查' })).toBe(button);
    expect(button).toHaveProperty('disabled', true);
    expect(document.getElementById(button.getAttribute('aria-describedby') ?? '')?.textContent)
      .toBe('暂时不能执行：正在检查');
  });

  it('keeps the button DOM node stable when conditional disabledReason toggles', () => {
    function ConditionalReason() {
      const [busy, setBusy] = useState(false);
      return (
        <>
          <button type="button" onClick={() => setBusy((value) => !value)}>切换忙碌</button>
          <Button disabled={busy} disabledReason={busy ? '正在保存' : undefined}>保存</Button>
        </>
      );
    }
    const { getByRole } = renderInteractive(<ConditionalReason />);
    const button = getByRole('button', { name: '保存' });
    fireEvent.click(getByRole('button', { name: '切换忙碌' }));
    expect(getByRole('button', { name: '保存' })).toBe(button);
    expect(button.parentElement?.className).toContain('cursor-not-allowed');
    fireEvent.click(getByRole('button', { name: '切换忙碌' }));
    expect(getByRole('button', { name: '保存' })).toBe(button);
    expect(button.parentElement?.className).not.toContain('cursor-not-allowed');
  });
});
