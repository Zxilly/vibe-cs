import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { SlidersHorizontal } from 'lucide-react';

import { Popover } from '../../design/feedback';
import { Button, Checkbox, Field, NativeSelect, Slider, cn } from '../../design/primitives';
import {
  DEFAULT_SCENE3D_QUALITY,
  SCENE3D_QUALITY_PRESETS,
  detectScene3DQualityPreset,
  fsrRenderScale,
  isFsr3TemporalActive,
  isScene3DFsrMode,
  isScene3DMsaaSamples,
  isScene3DQualityLevel,
  isScene3DQualityPreset,
  isScene3DShadowMode,
  isScene3DUpscalerMethod,
  resetScene3DQuality,
  setScene3DQuality,
  useScene3DQuality,
  useScene3DUpscalerCapabilities,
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
  const caps = useScene3DUpscalerCapabilities();
  const preset = detectScene3DQualityPreset(quality);
  const isDefault = quality === DEFAULT_SCENE3D_QUALITY;
  const fsrActive = quality.fsr !== 'off';
  const temporalActive = isFsr3TemporalActive(quality);
  const effectiveResolutionScale = fsrActive ? fsrRenderScale(quality.fsr) : quality.resolutionScale;
  const effectiveResolutionPercent = Math.round(effectiveResolutionScale * 100);
  const effectiveUpscaler =
    quality.upscalerMethod === 'dlss' && !caps.dlssAvailable
      ? (caps.fsr3Available ? 'temporal' : 'spatial')
      : quality.upscalerMethod;
  const upscalerBadge = effectiveUpscaler === 'dlss' ? 'DLSS' : 'FSR';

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
              value={quality.fsr}
              onChange={(event) => {
                const value = event.currentTarget.value;
                if (isScene3DFsrMode(value)) {
                  setScene3DQuality({ fsr: value });
                }
              }}
            >
              <option value="off"><Trans>关闭</Trans></option>
              <option value="native-aa"><Trans>原生抗锯齿 (100%)</Trans></option>
              <option value="ultra-quality"><Trans>超高品质 (77%)</Trans></option>
              <option value="quality"><Trans>品质 (67%)</Trans></option>
              <option value="balanced"><Trans>平衡 (59%)</Trans></option>
              <option value="performance"><Trans>性能 (50%)</Trans></option>
            </NativeSelect>
          )}
        </Field>

        {fsrActive && (
          <Field label={<Trans>超分算法</Trans>}>
            {(control) => (
              <NativeSelect
                {...control}
                size="sm"
                value={effectiveUpscaler}
                onChange={(event) => {
                  const value = event.currentTarget.value;
                  if (isScene3DUpscalerMethod(value)) {
                    setScene3DQuality({ upscalerMethod: value });
                  }
                }}
              >
                <option value="dlss" disabled={!caps.dlssAvailable}>
                  {caps.dlssAvailable ? (
                    <Trans>NVIDIA DLSS 4</Trans>
                  ) : (
                    <Trans>NVIDIA DLSS 4 (不可用)</Trans>
                  )}
                </option>
                <option value="temporal" disabled={!caps.fsr3Available}>
                  {caps.fsr3Available ? (
                    <Trans>AMD FSR 3.1</Trans>
                  ) : (
                    <Trans>AMD FSR 3.1 (不可用)</Trans>
                  )}
                </option>
                <option value="spatial"><Trans>AMD FSR 1 空间</Trans></option>
              </NativeSelect>
            )}
          </Field>
        )}

        <Field
          label={
            fsrActive ? (
              <Trans>渲染分辨率 ({effectiveResolutionPercent}% · {upscalerBadge})</Trans>
            ) : (
              <Trans>渲染分辨率 ({effectiveResolutionPercent}%)</Trans>
            )
          }
          hint={fsrActive ? <Trans>当前由超级分辨率档位控制渲染分辨率。</Trans> : undefined}
        >
          {() => (
            <Slider
              aria-label={t`渲染分辨率`}
              min={0.5}
              max={1.5}
              step={0.05}
              value={effectiveResolutionScale}
              disabled={fsrActive}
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

        <Field
          label={<Trans>多重采样抗锯齿</Trans>}
          hint={temporalActive ? <Trans>启用时域超分 (DLSS / FSR 3.1) 时自动关闭 MSAA。</Trans> : undefined}
        >
          {(control) => (
            <NativeSelect
              {...control}
              size="sm"
              disabled={temporalActive}
              value={String(temporalActive ? 1 : quality.msaaSamples)}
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
