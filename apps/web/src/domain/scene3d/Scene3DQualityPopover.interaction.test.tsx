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
    expect(screen.getByLabelText<HTMLSelectElement>('超级分辨率').value).toBe('temporal');
    expect(screen.getByLabelText<HTMLSelectElement>('超分档位').value).toBe('ultra-quality');
    expect(screen.getByLabelText<HTMLSelectElement>('多重采样抗锯齿').value).toBe('2x');
    expect(screen.getByLabelText<HTMLSelectElement>('动态阴影').value).toBe('all');
    expect(screen.getByLabelText<HTMLSelectElement>('环境光遮蔽').value).toBe('medium');
    expect(screen.getByLabelText<HTMLSelectElement>('视差遮蔽映射').value).toBe('high');
    expect(screen.getByRole<HTMLButtonElement>('button', { name: '恢复默认' }).disabled).toBe(true);
  });

  it('switches presets, transitions to custom on individual edits, and resets to default', () => {
    renderInteractive(<Scene3DQualityPopover />);
    fireEvent.click(screen.getByRole('button', { name: '画质' }));

    const presetSelect = screen.getByLabelText<HTMLSelectElement>('画质预设');
    const srModeSelect = screen.getByLabelText<HTMLSelectElement>('超级分辨率');
    const msaaSelect = screen.getByLabelText<HTMLSelectElement>('多重采样抗锯齿');
    const shadowsSelect = screen.getByLabelText<HTMLSelectElement>('动态阴影');
    const aoSelect = screen.getByLabelText<HTMLSelectElement>('环境光遮蔽');
    const pomSelect = screen.getByLabelText<HTMLSelectElement>('视差遮蔽映射');
    const resetButton = screen.getByRole<HTMLButtonElement>('button', { name: '恢复默认' });

    fireEvent.change(presetSelect, { target: { value: 'ultra' } });
    expect(getScene3DQuality()).toEqual(SCENE3D_QUALITY_PRESETS.ultra);
    expect(srModeSelect.value).toBe('off');
    expect(screen.queryByLabelText('超分档位')).toBeNull();
    expect(msaaSelect.value).toBe('4x');
    expect(aoSelect.value).toBe('high');
    expect(resetButton.disabled).toBe(false);

    // Re-enabling super resolution via FSR 1 Spatial restores the tier control.
    fireEvent.change(srModeSelect, { target: { value: 'spatial' } });
    expect(getScene3DQuality().upscalerMethod).toBe('spatial');
    expect(getScene3DQuality().fsr).toBe('ultra-quality');
    expect(screen.getByLabelText<HTMLSelectElement>('超分档位').value).toBe('ultra-quality');

    fireEvent.change(presetSelect, { target: { value: 'performance' } });
    expect(getScene3DQuality()).toEqual(SCENE3D_QUALITY_PRESETS.performance);
    expect(srModeSelect.value).toBe('temporal');
    expect(screen.getByLabelText<HTMLSelectElement>('超分档位').value).toBe('balanced');
    expect(msaaSelect.value).toBe('off');
    expect(shadowsSelect.value).toBe('sun');
    expect(aoSelect.value).toBe('off');
    expect(pomSelect.value).toBe('off');

    // Editing an individual control switches the preset selector to custom.
    fireEvent.change(pomSelect, { target: { value: 'medium' } });
    expect(presetSelect.value).toBe('custom');
    expect(getScene3DQuality().parallaxOcclusion).toBe('medium');

    fireEvent.change(screen.getByLabelText<HTMLSelectElement>('超分档位'), {
      target: { value: 'performance' },
    });
    expect(getScene3DQuality().fsr).toBe('performance');

    fireEvent.change(msaaSelect, { target: { value: '4x' } });
    expect(getScene3DQuality().msaa).toBe('4x');

    fireEvent.change(shadowsSelect, { target: { value: 'all' } });
    expect(getScene3DQuality().dynamicShadows).toBe('all');

    fireEvent.change(aoSelect, { target: { value: 'high' } });
    expect(getScene3DQuality().ambientOcclusion).toBe('high');

    // Reset restores the default high preset and disables the reset button again.
    fireEvent.click(resetButton);
    expect(getScene3DQuality()).toEqual(DEFAULT_SCENE3D_QUALITY);
    expect(presetSelect.value).toBe('high');
    expect(srModeSelect.value).toBe('temporal');
    expect(screen.getByLabelText<HTMLSelectElement>('超分档位').value).toBe('ultra-quality');
    expect(resetButton.disabled).toBe(true);
  });
});
