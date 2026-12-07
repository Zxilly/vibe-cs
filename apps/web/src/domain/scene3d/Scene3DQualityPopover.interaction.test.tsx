import { act, cleanup, fireEvent, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';

import { renderInteractive } from '../../test/render';
import {
  DEFAULT_SCENE3D_QUALITY,
  SCENE3D_QUALITY_PRESETS,
  SCENE3D_QUALITY_STORAGE_KEY,
  getScene3DQuality,
  resetScene3DQuality,
} from './scene3dQuality';
import { Scene3DQualityPopover } from './Scene3DQualityPopover';

beforeEach(() => {
  localStorage.clear();
  resetScene3DQuality();
});

afterEach(() => {
  cleanup();
  localStorage.clear();
  resetScene3DQuality();
});

describe('Scene3DQualityPopover', () => {
  it('opens the quality settings panel and displays default high preset values', () => {
    renderInteractive(<Scene3DQualityPopover />);

    const trigger = screen.getByRole('button', { name: '画质' });
    expect(trigger.getAttribute('aria-expanded')).toBe('false');

    fireEvent.click(trigger);

    expect(screen.getByRole('dialog', { name: '画质设置' })).toBeTruthy();
    expect(screen.getByLabelText<HTMLSelectElement>('画质预设').value).toBe('high');
    expect(screen.getByLabelText<HTMLSelectElement>('多重采样抗锯齿').value).toBe('4');
    expect(screen.getByLabelText<HTMLSelectElement>('环境光遮蔽').value).toBe('medium');
    expect(screen.getByLabelText<HTMLSelectElement>('动态阴影').value).toBe('all');
    expect(screen.getByLabelText<HTMLSelectElement>('视差遮蔽映射').value).toBe('high');
    expect(screen.getByRole<HTMLButtonElement>('button', { name: '恢复默认' }).disabled).toBe(true);
  });

  it('switches presets, edits individual controls into custom mode, and resets to default', () => {
    renderInteractive(<Scene3DQualityPopover />);
    fireEvent.click(screen.getByRole('button', { name: '画质' }));

    const presetSelect = screen.getByLabelText<HTMLSelectElement>('画质预设');
    const resetButton = screen.getByRole<HTMLButtonElement>('button', { name: '恢复默认' });

    fireEvent.change(presetSelect, { target: { value: 'ultra' } });
    expect(getScene3DQuality()).toEqual(SCENE3D_QUALITY_PRESETS.ultra);
    expect(resetButton.disabled).toBe(false);

    fireEvent.change(presetSelect, { target: { value: 'performance' } });
    expect(getScene3DQuality()).toEqual(SCENE3D_QUALITY_PRESETS.performance);

    fireEvent.change(screen.getByLabelText('多重采样抗锯齿'), { target: { value: '2' } });
    expect(getScene3DQuality().msaaSamples).toBe(2);
    expect(presetSelect.value).toBe('custom');

    fireEvent.change(screen.getByLabelText('环境光遮蔽'), { target: { value: 'high' } });
    expect(getScene3DQuality().aoLevel).toBe('high');

    const bloomBox = screen.getByRole<HTMLInputElement>('checkbox', { name: '高光泛光' });
    fireEvent.click(bloomBox);
    expect(getScene3DQuality().bloomEnabled).toBe(true);

    const exposureSlider = screen.getByRole('slider', { name: '画面曝光' });
    fireEvent.keyDown(exposureSlider, { key: 'ArrowRight' });
    expect(presetSelect.value).toBe('custom');

    fireEvent.click(resetButton);
    expect(getScene3DQuality()).toEqual(DEFAULT_SCENE3D_QUALITY);
    expect(presetSelect.value).toBe('high');
    expect(resetButton.disabled).toBe(true);
  });

  it('reacts to cross-tab storage updates cleanly', () => {
    renderInteractive(<Scene3DQualityPopover />);
    fireEvent.click(screen.getByRole('button', { name: '画质' }));

    const nextRaw = JSON.stringify(SCENE3D_QUALITY_PRESETS.performance);
    localStorage.setItem(SCENE3D_QUALITY_STORAGE_KEY, nextRaw);
    act(() => {
      window.dispatchEvent(
        new StorageEvent('storage', {
          key: SCENE3D_QUALITY_STORAGE_KEY,
          newValue: nextRaw,
        }),
      );
    });

    expect(screen.getByLabelText<HTMLSelectElement>('画质预设').value).toBe('performance');
    expect(screen.getByLabelText<HTMLSelectElement>('多重采样抗锯齿').value).toBe('1');
  });
});
