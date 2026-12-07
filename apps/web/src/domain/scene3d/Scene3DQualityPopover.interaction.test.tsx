import { cleanup, fireEvent, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';

import { renderInteractive } from '../../test/render';
import {
  DEFAULT_SCENE3D_QUALITY,
  SCENE3D_QUALITY_PRESETS,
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
    expect(screen.getByRole<HTMLButtonElement>('button', { name: '恢复默认' }).disabled).toBe(true);
  });

  it('switches presets, transitions to custom on slider edits, and resets to default', () => {
    renderInteractive(<Scene3DQualityPopover />);
    fireEvent.click(screen.getByRole('button', { name: '画质' }));

    const presetSelect = screen.getByLabelText<HTMLSelectElement>('画质预设');
    const resetButton = screen.getByRole<HTMLButtonElement>('button', { name: '恢复默认' });

    fireEvent.change(presetSelect, { target: { value: 'ultra' } });
    expect(getScene3DQuality()).toEqual(SCENE3D_QUALITY_PRESETS.ultra);
    expect(resetButton.disabled).toBe(false);

    fireEvent.change(presetSelect, { target: { value: 'performance' } });
    expect(getScene3DQuality()).toEqual(SCENE3D_QUALITY_PRESETS.performance);

    const exposureSlider = screen.getByRole('slider', { name: '画面曝光' });
    fireEvent.keyDown(exposureSlider, { key: 'ArrowRight' });
    expect(presetSelect.value).toBe('custom');

    fireEvent.click(resetButton);
    expect(getScene3DQuality()).toEqual(DEFAULT_SCENE3D_QUALITY);
    expect(presetSelect.value).toBe('high');
    expect(resetButton.disabled).toBe(true);
  });
});
