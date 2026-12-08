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
    expect(screen.getByLabelText<HTMLSelectElement>('超级分辨率').value).toBe('ultra-quality');
    expect(screen.getByLabelText<HTMLSelectElement>('超分算法').value).toBe('dlss');
    expect(screen.getByLabelText<HTMLSelectElement>('多重采样抗锯齿').value).toBe('1');
    expect(screen.getByLabelText<HTMLSelectElement>('多重采样抗锯齿').disabled).toBe(true);
    expect(screen.getByLabelText<HTMLSelectElement>('环境光遮蔽').value).toBe('high');
    expect(screen.getByLabelText<HTMLSelectElement>('动态阴影').value).toBe('all');
    expect(screen.getByLabelText<HTMLSelectElement>('视差遮蔽映射').value).toBe('high');
    expect(screen.getByRole<HTMLButtonElement>('button', { name: '恢复默认' }).disabled).toBe(true);
  });

  it('switches presets, toggles FSR 3 temporal / FSR 1 spatial constraints, and resets to default', () => {
    renderInteractive(<Scene3DQualityPopover />);
    fireEvent.click(screen.getByRole('button', { name: '画质' }));

    const presetSelect = screen.getByLabelText<HTMLSelectElement>('画质预设');
    const fsrSelect = screen.getByLabelText<HTMLSelectElement>('超级分辨率');
    const msaaSelect = screen.getByLabelText<HTMLSelectElement>('多重采样抗锯齿');
    const resetButton = screen.getByRole<HTMLButtonElement>('button', { name: '恢复默认' });

    fireEvent.change(presetSelect, { target: { value: 'ultra' } });
    expect(getScene3DQuality()).toEqual(SCENE3D_QUALITY_PRESETS.ultra);
    expect(resetButton.disabled).toBe(false);

    fireEvent.change(presetSelect, { target: { value: 'balanced' } });
    expect(getScene3DQuality()).toEqual(SCENE3D_QUALITY_PRESETS.balanced);
    expect(fsrSelect.value).toBe('quality');
    expect(screen.getByLabelText<HTMLSelectElement>('超分算法').value).toBe('dlss');
    expect(msaaSelect.disabled).toBe(true);
    expect(msaaSelect.value).toBe('1');
    expect(screen.getByText('启用时域超分 (DLSS / FSR 3.1) 时自动关闭 MSAA。')).toBeTruthy();
    expect(screen.getByText('当前由超级分辨率档位控制渲染分辨率。')).toBeTruthy();
    expect(screen.getByRole('slider', { name: '渲染分辨率' }).getAttribute('data-disabled')).not.toBeNull();

    fireEvent.change(screen.getByLabelText('超分算法'), { target: { value: 'temporal' } });
    expect(getScene3DQuality().upscalerMethod).toBe('temporal');
    expect(msaaSelect.disabled).toBe(true);
    fireEvent.change(fsrSelect, { target: { value: 'native-aa' } });
    expect(getScene3DQuality().fsr).toBe('native-aa');
    expect(msaaSelect.disabled).toBe(true);

    fireEvent.change(screen.getByLabelText('超分算法'), { target: { value: 'spatial' } });
    expect(getScene3DQuality().upscalerMethod).toBe('spatial');
    expect(presetSelect.value).toBe('custom');
    expect(msaaSelect.disabled).toBe(false);
    expect(msaaSelect.value).toBe('1');
    expect(screen.queryByText('启用时域超分 (DLSS / FSR 3.1) 时自动关闭 MSAA。')).toBeNull();

    fireEvent.change(fsrSelect, { target: { value: 'off' } });
    expect(getScene3DQuality().fsr).toBe('off');
    expect(screen.queryByLabelText('超分算法')).toBeNull();
    expect(screen.queryByText('当前由超级分辨率档位控制渲染分辨率。')).toBeNull();
    expect(screen.getByRole('slider', { name: '渲染分辨率' }).getAttribute('data-disabled')).toBeNull();

    fireEvent.change(msaaSelect, { target: { value: '4' } });
    expect(getScene3DQuality().msaaSamples).toBe(4);

    fireEvent.change(screen.getByLabelText('环境光遮蔽'), { target: { value: 'high' } });
    expect(getScene3DQuality().aoLevel).toBe('high');

    const bloomBox = screen.getByRole<HTMLInputElement>('checkbox', { name: '高光泛光' });
    fireEvent.click(bloomBox);
    expect(getScene3DQuality().bloomEnabled).toBe(false);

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
    expect(screen.getByLabelText<HTMLSelectElement>('超级分辨率').value).toBe('balanced');
    expect(screen.getByLabelText<HTMLSelectElement>('超分算法').value).toBe('dlss');
    expect(screen.getByLabelText<HTMLSelectElement>('多重采样抗锯齿').value).toBe('1');
  });
});
