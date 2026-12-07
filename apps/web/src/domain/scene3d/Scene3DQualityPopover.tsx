import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { SlidersHorizontal } from 'lucide-react';

import { Popover } from '../../design/feedback';
import { Button, Field, NativeSelect, Slider, cn } from '../../design/primitives';
import {
  DEFAULT_SCENE3D_QUALITY,
  SCENE3D_QUALITY_PRESETS,
  detectScene3DQualityPreset,
  isScene3DQualityPreset,
  resetScene3DQuality,
  setScene3DQuality,
  useScene3DQuality,
} from './scene3dQuality';

export interface Scene3DQualityPopoverProps {
  readonly align?: 'start' | 'center' | 'end' | undefined;
  readonly side?: 'top' | 'right' | 'bottom' | 'left' | undefined;
  readonly className?: string | undefined;
}

export function Scene3DQualityPopover({
  align = 'end',
  side = 'bottom',
  className,
}: Scene3DQualityPopoverProps) {
  const quality = useScene3DQuality();
  const preset = detectScene3DQualityPreset(quality);
  const isDefault = quality.resolutionScale === DEFAULT_SCENE3D_QUALITY.resolutionScale
    && quality.exposureBias === DEFAULT_SCENE3D_QUALITY.exposureBias;

  return (
    <Popover
      label={t`画质设置`}
      side={side}
      align={align}
      width="panel"
      className="space-y-3"
      trigger={
        <Button variant="secondary" size="sm" className={cn('gap-1.5', className)}>
          <SlidersHorizontal className="size-3.5" aria-hidden="true" />
          <Trans>画质</Trans>
        </Button>
      }
    >
      <div className="flex items-center justify-between gap-2 border-b border-divider pb-2">
        <span className="font-heading text-xs font-medium text-text">
          <Trans>3D 原生画质</Trans>
        </span>
        <Button
          variant="ghost"
          size="sm"
          disabled={isDefault}
          onClick={() => resetScene3DQuality()}
        >
          <Trans>恢复默认</Trans>
        </Button>
      </div>

      <div className="space-y-2.5">
        <Field label={<Trans>画质预设</Trans>}>
          {(control) => (
            <NativeSelect
              {...control}
              size="sm"
              value={preset}
              onChange={(event) => {
                const value = event.currentTarget.value;
                if (isScene3DQualityPreset(value)) {
                  setScene3DQuality(SCENE3D_QUALITY_PRESETS[value]);
                }
              }}
            >
              <option value="ultra"><Trans>超高 (125%)</Trans></option>
              <option value="high"><Trans>高 (100%)</Trans></option>
              <option value="balanced"><Trans>平衡 (85%)</Trans></option>
              <option value="performance"><Trans>性能 (67%)</Trans></option>
              <option value="custom" disabled><Trans>自定义</Trans></option>
            </NativeSelect>
          )}
        </Field>

        <Field label={<Trans>渲染分辨率 ({Math.round(quality.resolutionScale * 100)}%)</Trans>}>
          {() => (
            <Slider
              aria-label={t`渲染分辨率`}
              min={0.5}
              max={1.5}
              step={0.05}
              value={quality.resolutionScale}
              onChange={(resolutionScale) => setScene3DQuality({ ...quality, resolutionScale })}
            />
          )}
        </Field>

        <Field label={<Trans>画面曝光 ({quality.exposureBias.toFixed(2)}×)</Trans>}>
          {() => (
            <Slider
              aria-label={t`画面曝光`}
              min={0.5}
              max={1.8}
              step={0.05}
              value={quality.exposureBias}
              onChange={(exposureBias) => setScene3DQuality({ ...quality, exposureBias })}
            />
          )}
        </Field>
      </div>
    </Popover>
  );
}
