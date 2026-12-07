import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { SlidersHorizontal } from 'lucide-react';

import { Popover } from '../../design/feedback';
import { Button, Checkbox, Field, NativeSelect, Slider, cn } from '../../design/primitives';
import {
  DEFAULT_SCENE3D_QUALITY,
  SCENE3D_QUALITY_PRESETS,
  detectScene3DQualityPreset,
  isScene3DMsaaSamples,
  isScene3DQualityLevel,
  isScene3DQualityPreset,
  isScene3DShadowMode,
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
  const isDefault = quality === DEFAULT_SCENE3D_QUALITY;

  return (
    <Popover
      label={t`画质设置`}
      side={side}
      align={align}
      width="panel"
      className="max-h-[75vh] space-y-3 overflow-y-auto"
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
              onChange={(resolutionScale) => setScene3DQuality({ resolutionScale })}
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
              onChange={(exposureBias) => setScene3DQuality({ exposureBias })}
            />
          )}
        </Field>

        <Field label={<Trans>多重采样抗锯齿</Trans>}>
          {(control) => (
            <NativeSelect
              {...control}
              size="sm"
              value={String(quality.msaaSamples)}
              onChange={(event) => {
                const parsed = Number(event.currentTarget.value);
                if (isScene3DMsaaSamples(parsed)) {
                  setScene3DQuality({ msaaSamples: parsed });
                }
              }}
            >
              <option value="1"><Trans>关闭</Trans></option>
              <option value="2">2x</option>
              <option value="4">4x</option>
            </NativeSelect>
          )}
        </Field>

        <Field label={<Trans>环境光遮蔽</Trans>}>
          {(control) => (
            <NativeSelect
              {...control}
              size="sm"
              value={quality.aoLevel}
              onChange={(event) => {
                const value = event.currentTarget.value;
                if (isScene3DQualityLevel(value)) {
                  setScene3DQuality({ aoLevel: value });
                }
              }}
            >
              <option value="off"><Trans>关闭</Trans></option>
              <option value="medium"><Trans>中</Trans></option>
              <option value="high"><Trans>高</Trans></option>
            </NativeSelect>
          )}
        </Field>

        <Field label={<Trans>动态阴影</Trans>}>
          {(control) => (
            <NativeSelect
              {...control}
              size="sm"
              value={quality.shadowMode}
              onChange={(event) => {
                const value = event.currentTarget.value;
                if (isScene3DShadowMode(value)) {
                  setScene3DQuality({ shadowMode: value });
                }
              }}
            >
              <option value="sun"><Trans>仅太阳</Trans></option>
              <option value="all"><Trans>全部</Trans></option>
            </NativeSelect>
          )}
        </Field>

        <Field label={<Trans>视差遮蔽映射</Trans>}>
          {(control) => (
            <NativeSelect
              {...control}
              size="sm"
              value={quality.pomLevel}
              onChange={(event) => {
                const value = event.currentTarget.value;
                if (isScene3DQualityLevel(value)) {
                  setScene3DQuality({ pomLevel: value });
                }
              }}
            >
              <option value="off"><Trans>关闭</Trans></option>
              <option value="medium"><Trans>中</Trans></option>
              <option value="high"><Trans>高</Trans></option>
            </NativeSelect>
          )}
        </Field>

        <Field label={<Trans>画面锐化 ({Math.round(quality.fsrSharpness * 100)}%)</Trans>}>
          {() => (
            <Slider
              aria-label={t`画面锐化`}
              min={0}
              max={1}
              step={0.05}
              value={quality.fsrSharpness}
              onChange={(fsrSharpness) => setScene3DQuality({ fsrSharpness })}
            />
          )}
        </Field>

        <div className="pt-0.5">
          <Checkbox
            size="sm"
            checked={quality.bloomEnabled}
            onChange={(bloomEnabled) => setScene3DQuality({ bloomEnabled })}
          >
            <Trans>高光泛光</Trans>
          </Checkbox>
        </div>
      </div>
    </Popover>
  );
}
