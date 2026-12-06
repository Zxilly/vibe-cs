import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { SlidersHorizontal } from 'lucide-react';

import { Popover } from '../../design/feedback';
import { Button, Field, NativeSelect, cn } from '../../design/primitives';
import {
  DEFAULT_SCENE3D_QUALITY,
  SCENE3D_QUALITY_PRESETS,
  detectScene3DQualityPreset,
  isScene3DDynamicShadowsMode,
  isScene3DFsrMode,
  isScene3DMsaaMode,
  isScene3DQualityLevel,
  isScene3DQualityPreset,
  isScene3DUpscalerMethod,
  resetScene3DQuality,
  setScene3DQuality,
  useScene3DQuality,
  type Scene3DUpscalerMethod,
} from './scene3dQuality';

export interface Scene3DQualityPopoverProps {
  readonly align?: 'start' | 'center' | 'end' | undefined;
  readonly side?: 'top' | 'right' | 'bottom' | 'left' | undefined;
  readonly className?: string | undefined;
}

const SUPER_RESOLUTION_OFF = 'off' as const;

export function Scene3DQualityPopover({
  align = 'end',
  side = 'bottom',
  className,
}: Scene3DQualityPopoverProps) {
  const quality = useScene3DQuality();
  const preset = detectScene3DQualityPreset(quality);
  const isDefault = quality === DEFAULT_SCENE3D_QUALITY;
  const superResolutionMode: typeof SUPER_RESOLUTION_OFF | Scene3DUpscalerMethod =
    quality.fsr === SUPER_RESOLUTION_OFF ? SUPER_RESOLUTION_OFF : quality.upscalerMethod;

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
          <Trans>3D 画质</Trans>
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
              <option value="ultra"><Trans>超高</Trans></option>
              <option value="high"><Trans>高</Trans></option>
              <option value="balanced"><Trans>平衡</Trans></option>
              <option value="performance"><Trans>性能</Trans></option>
              <option value="custom" disabled><Trans>自定义</Trans></option>
            </NativeSelect>
          )}
        </Field>

        <Field label={<Trans>超级分辨率</Trans>}>
          {(control) => (
            <NativeSelect
              {...control}
              size="sm"
              value={superResolutionMode}
              onChange={(event) => {
                const value = event.currentTarget.value;
                if (value === SUPER_RESOLUTION_OFF) {
                  setScene3DQuality({ fsr: SUPER_RESOLUTION_OFF });
                  return;
                }
                if (isScene3DUpscalerMethod(value)) {
                  setScene3DQuality({
                    upscalerMethod: value,
                    fsr: quality.fsr === SUPER_RESOLUTION_OFF ? DEFAULT_SCENE3D_QUALITY.fsr : quality.fsr,
                  });
                }
              }}
            >
              <option value={SUPER_RESOLUTION_OFF}><Trans>关闭</Trans></option>
              <option value="temporal"><Trans>FSR 3 时域</Trans></option>
              <option value="spatial"><Trans>FSR 1 空间</Trans></option>
            </NativeSelect>
          )}
        </Field>

        {quality.fsr !== SUPER_RESOLUTION_OFF && (
          <Field label={<Trans>超分档位</Trans>}>
            {(control) => (
              <NativeSelect
                {...control}
                size="sm"
                value={quality.fsr}
                onChange={(event) => {
                  const value = event.currentTarget.value;
                  if (isScene3DFsrMode(value)) {
                    setScene3DQuality({ fsr: value });
                  }
                }}
              >
                <option value="ultra-quality"><Trans>超高品质 (77%)</Trans></option>
                <option value="quality"><Trans>品质 (67%)</Trans></option>
                <option value="balanced"><Trans>平衡 (59%)</Trans></option>
                <option value="performance"><Trans>性能 (50%)</Trans></option>
              </NativeSelect>
            )}
          </Field>
        )}

        <Field label={<Trans>多重采样抗锯齿</Trans>}>
          {(control) => (
            <NativeSelect
              {...control}
              size="sm"
              value={quality.msaa}
              onChange={(event) => {
                const value = event.currentTarget.value;
                if (isScene3DMsaaMode(value)) {
                  setScene3DQuality({ msaa: value });
                }
              }}
            >
              <option value="off"><Trans>关闭</Trans></option>
              <option value="2x">2x</option>
              <option value="4x">4x</option>
            </NativeSelect>
          )}
        </Field>

        <Field label={<Trans>动态阴影</Trans>}>
          {(control) => (
            <NativeSelect
              {...control}
              size="sm"
              value={quality.dynamicShadows}
              onChange={(event) => {
                const value = event.currentTarget.value;
                if (isScene3DDynamicShadowsMode(value)) {
                  setScene3DQuality({ dynamicShadows: value });
                }
              }}
            >
              <option value="sun"><Trans>仅太阳</Trans></option>
              <option value="all"><Trans>全部</Trans></option>
            </NativeSelect>
          )}
        </Field>

        <Field label={<Trans>环境光遮蔽</Trans>}>
          {(control) => (
            <NativeSelect
              {...control}
              size="sm"
              value={quality.ambientOcclusion}
              onChange={(event) => {
                const value = event.currentTarget.value;
                if (isScene3DQualityLevel(value)) {
                  setScene3DQuality({ ambientOcclusion: value });
                }
              }}
            >
              <option value="off"><Trans>关闭</Trans></option>
              <option value="medium"><Trans>中</Trans></option>
              <option value="high"><Trans>高</Trans></option>
            </NativeSelect>
          )}
        </Field>

        <Field label={<Trans>视差遮蔽映射</Trans>}>
          {(control) => (
            <NativeSelect
              {...control}
              size="sm"
              value={quality.parallaxOcclusion}
              onChange={(event) => {
                const value = event.currentTarget.value;
                if (isScene3DQualityLevel(value)) {
                  setScene3DQuality({ parallaxOcclusion: value });
                }
              }}
            >
              <option value="off"><Trans>关闭</Trans></option>
              <option value="medium"><Trans>中</Trans></option>
              <option value="high"><Trans>高</Trans></option>
            </NativeSelect>
          )}
        </Field>
      </div>
    </Popover>
  );
}
