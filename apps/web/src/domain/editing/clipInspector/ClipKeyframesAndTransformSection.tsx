import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { ChevronLeft, ChevronRight, Diamond } from 'lucide-react';
import { lazy, Suspense, useState } from 'react';

import { formatMillisecondTimecode } from '../../../design/timeline/timeScale';
import { Button, NativeSelect, cn } from '../../../design/primitives';
import type {
  EditorKeyframeInterpolation,
  EditorKeyframeProperty,
  TimelineClip,
  TimelineTrack,
} from '../../../shared/desktop/dto';
import { CommitInput, type CommitResult } from '../CommitInput';
import {
  clipKeyframeAtTime,
  evaluateClipKeyframeProperty,
  applySegmentInterpolation,
  removeClipKeyframe,
  setClipPanAtTime,
  setClipVolumeAtTime,
  transformAnimationBlockReason,
  type TransformAnimationBlockReason,
  updateClipKeyframeTangent,
  upsertClipKeyframe,
} from '../keyframeEditing';
import { keyframePropertyLabel } from './clipInspectorHelpers';

const KeyframeCurveEditor = lazy(() =>
  import('./KeyframeCurveEditor').then(({ KeyframeCurveEditor }) => ({ default: KeyframeCurveEditor })),
);

function transformBlockTooltip(reason: TransformAnimationBlockReason | null): string | undefined {
  switch (reason) {
    case 'scale_blocked_by_rotation_keyframes':
      return t`FFmpeg 导出不支持同时启用缩放动画与旋转动画，请先移除旋转关键帧`;
    case 'scale_blocked_by_static_rotation':
      return t`FFmpeg 导出不支持在非零旋转角度下启用缩放动画，请先将旋转归零`;
    case 'rotation_blocked_by_scale_keyframes':
      return t`FFmpeg 导出不支持同时启用缩放动画与旋转动画，请先移除缩放关键帧`;
    case null:
      return undefined;
  }
}

export function ClipKeyframesAndTransformSection({
  clip,
  track,
  readOnly,
  fps,
  localTime,
  onSeek,
  commit,
  commitNumber,
}: {
  readonly clip: TimelineClip;
  readonly track: TimelineTrack;
  readonly readOnly: boolean;
  readonly fps: number;
  readonly localTime: number;
  readonly onSeek: (seconds: number) => void;
  readonly commit: (next: TimelineClip) => CommitResult;
  readonly commitNumber: (apply: (value: number) => TimelineClip) => (text: string) => CommitResult;
}) {
  const keyframeTimes = [...new Set(clip.keyframes.map((keyframe) => keyframe.time))].toSorted((left, right) => left - right);
  const [chosenProperty, chooseProperty] = useState<EditorKeyframeProperty | null>(null);
  const properties = [...new Set(clip.keyframes.map((point) => point.property))];
  const activeProperty = chosenProperty && properties.includes(chosenProperty) ? chosenProperty
    : clip.keyframes.find((point) => Math.abs(point.time - localTime) <= 0.5 / fps)?.property ?? properties[0];
  const channel = clip.keyframes.filter((point) => point.property === activeProperty).toSorted((a, b) => a.time - b.time);
  const index = Math.max(0, Math.min(channel.length - 2, channel.findLastIndex((point) => point.time <= localTime + 0.5 / fps)));
  const keyframe = channel[index];
  const end = channel[index + 1];
  const propLabel = keyframe ? keyframePropertyLabel(keyframe.property) : '';
  const previousKeyframeTime = keyframeTimes.toReversed().find((time) => time < localTime - 0.5 / fps);
  const nextKeyframeTime = keyframeTimes.find((time) => time > localTime + 0.5 / fps);
  const visualProperties: Array<{
    readonly property: Exclude<EditorKeyframeProperty, 'volume' | 'pan'>;
    readonly label: string;
    readonly step: number;
    readonly min?: number;
    readonly max?: number;
  }> = track.kind === 'audio'
    ? []
    : clip.text !== null
      ? [
        { property: 'x', label: t`位置 X`, step: 1 },
        { property: 'y', label: t`位置 Y`, step: 1 },
        { property: 'opacity', label: t`透明度`, step: 0.01, min: 0, max: 1 },
      ]
      : [
        { property: 'x', label: t`位置 X`, step: 1 },
        { property: 'y', label: t`位置 Y`, step: 1 },
        { property: 'scale_x', label: t`水平缩放`, step: 0.01, min: 0.01, max: 10 },
        { property: 'scale_y', label: t`垂直缩放`, step: 0.01, min: 0.01, max: 10 },
        { property: 'rotation', label: t`旋转`, step: 1 },
        { property: 'opacity', label: t`透明度`, step: 0.01, min: 0, max: 1 },
      ];

  const audioProperties = [
    { property: 'volume' as const, label: t`音量`, min: 0, max: 4, step: 0.01, fallback: clip.placement.volume },
    { property: 'pan' as const, label: t`声像`, min: -1, max: 1, step: 0.01, fallback: clip.placement.pan },
  ];

  return (
    <>
      {clip.text !== null || track.kind === 'text' || track.kind === 'caption' ? null : (
        <section className="mt-4 border-t border-divider pt-3" aria-label={t`音频自动化`}>
          {audioProperties.map(({ property, label, min, max, step, fallback }) => {
            const propertyKeyframes = clip.keyframes.filter((keyframe) => keyframe.property === property);
            const current = clipKeyframeAtTime(clip, property, localTime, fps);
            const value = evaluateClipKeyframeProperty(clip, property, localTime, fallback);
            return (
              <div key={property} className="mt-2 grid grid-cols-[minmax(0,1fr)_88px_28px] items-center gap-2 text-xs">
                <span>{label}{propertyKeyframes.length === 0 ? null : <span className="ml-1 text-xs text-neutral-500">{propertyKeyframes.length}</span>}</span>
                <CommitInput
                  type="number"
                  min={min}
                  max={max}
                  step={step}
                  mono
                  className="px-2"
                  disabled={readOnly}
                  value={value}
                  aria-label={label}
                  onCommit={commitNumber((next) => property === 'volume'
                    ? setClipVolumeAtTime(clip, localTime, next, fps, globalThis.crypto.randomUUID())
                    : setClipPanAtTime(clip, localTime, next, fps, globalThis.crypto.randomUUID()))}
                />
                <Button
                  variant="secondary"
                  size="xs"
                  icon
                  className={cn(
                    'size-7 rounded-sm border-divider',
                    current !== null && 'border-accent-300 bg-accent-100 text-accent-700 hover:not-disabled:bg-accent-100',
                  )}
                  disabled={readOnly}
                  aria-label={current === null ? t`在播放头添加 ${label} 关键帧` : t`删除播放头的 ${label} 关键帧`}
                  onClick={() => commit(current === null
                    ? upsertClipKeyframe(clip, property, localTime, value, globalThis.crypto.randomUUID(), fps)
                    : removeClipKeyframe(clip, property, localTime, fps))}
                >
                  <Diamond className="size-3" fill={current === null ? 'none' : 'currentColor'} aria-hidden="true" />
                </Button>
              </div>
            );
          })}
        </section>
      )}
      {keyframe && (
        <section className="mt-3 border-t border-divider pt-3" aria-label={t`关键帧插值`}>
          <div className="mb-2 flex items-center justify-between gap-1">
            <h2 className="text-xs font-semibold"><Trans>关键帧插值</Trans></h2>
            <span className="font-mono text-xs text-neutral-500">
              {keyframe.value.toFixed(2)}{end && ` → ${end.value.toFixed(2)}`}
            </span>
          </div>
          <div className="grid grid-cols-2 items-center gap-1.5 text-xs">
            <NativeSelect size="sm" aria-label={t`曲线属性`} value={keyframe.property}
              onChange={(event) => chooseProperty(event.currentTarget.value as EditorKeyframeProperty)}>
              {properties.map((property) => <option key={property} value={property}>{keyframePropertyLabel(property)}</option>)}
            </NativeSelect>
            <NativeSelect size="sm" aria-label={t`${propLabel} 插值`} disabled={readOnly} value={keyframe.interpolation}
              onChange={(event) => commit(applySegmentInterpolation(clip, keyframe.id, event.currentTarget.value as EditorKeyframeInterpolation))}>
              <option value="hold"><Trans>保持</Trans></option>
              <option value="linear"><Trans>线性</Trans></option>
              <option value="bezier">Bézier</option>
              <option value="ease_in"><Trans>缓入</Trans></option>
              <option value="ease_out"><Trans>缓出</Trans></option>
              <option value="ease_in_out"><Trans>缓入缓出</Trans></option>
            </NativeSelect>
            {[keyframe, end].map((point) => point && (
              <Button key={point.id} variant="ghost" size="xs" className="px-0 font-mono text-xs text-neutral-600"
                onClick={() => onSeek(clip.placement.start + point.time)}>
                {point === keyframe && <ChevronLeft className="size-3" />}
                {formatMillisecondTimecode(point.time)}
                {point === end && <ChevronRight className="size-3" />}
              </Button>
            ))}
            <Suspense fallback={null}>
              <KeyframeCurveEditor clip={clip} keyframe={keyframe} localTime={localTime} readOnly={readOnly} commit={commit} />
            </Suspense>
            {keyframe.interpolation === 'bezier' && end && ([
              [keyframe, 'out_tangent', t`出切线`],
              [end, 'in_tangent', t`入切线`],
            ] as const).map(([point, field, label]) => (
              <label key={field} className="flex min-w-0 flex-col gap-1">
                {label}
                <CommitInput type="number" step={0.1} mono className="px-2" aria-label={t`${propLabel} ${label}`}
                  disabled={readOnly} value={Number(point[field].toFixed(6))}
                  onCommit={commitNumber((value) => updateClipKeyframeTangent(clip, point.id, field, value))}
                />
              </label>
            ))}
          </div>
        </section>
      )}
      {visualProperties.length === 0 ? null : (
        <section className="mt-4 border-t border-divider pt-3" aria-label={t`变换与关键帧`}>
          <div className="mb-2 flex items-center gap-2">
            <h2 className="text-xs font-semibold"><Trans>变换</Trans></h2>
            <span className="flex items-center overflow-hidden rounded-sm border border-divider">
              <Button
                variant="ghost"
                size="xs"
                icon
                className="rounded-none border-0"
                aria-label={t`上一个关键帧`}
                disabled={previousKeyframeTime === undefined}
                onClick={() => previousKeyframeTime === undefined ? undefined : onSeek(clip.placement.start + previousKeyframeTime)}
              ><ChevronLeft className="size-3" aria-hidden="true" /></Button>
              <Button
                variant="ghost"
                size="xs"
                icon
                className="rounded-none border-0 border-l border-divider"
                aria-label={t`下一个关键帧`}
                disabled={nextKeyframeTime === undefined}
                onClick={() => nextKeyframeTime === undefined ? undefined : onSeek(clip.placement.start + nextKeyframeTime)}
              ><ChevronRight className="size-3" aria-hidden="true" /></Button>
            </span>
            <span className="ml-auto font-mono text-xs text-neutral-500"><Trans>片段内</Trans> {localTime.toFixed(3)}s</span>
          </div>
          {visualProperties.map(({ property, label, step, min, max }) => {
            const propertyKeyframes = clip.keyframes.filter((keyframe) => keyframe.property === property);
            const current = clipKeyframeAtTime(clip, property, localTime, fps);
            const blockReason = transformAnimationBlockReason(clip, property);
            const animationAllowed = blockReason === null;
            const blockTooltip = transformBlockTooltip(blockReason);
            const inputBlockedByExport = !animationAllowed && (property === 'rotation' || propertyKeyframes.length > 0);
            const buttonBlockedByExport = current === null && !animationAllowed;
            const fallback = clip.transform[property];
            const value = evaluateClipKeyframeProperty(clip, property, localTime, fallback);
            return (
              <div key={property} className="mt-2 grid grid-cols-[minmax(0,1fr)_88px_28px] items-center gap-2 text-xs">
                <span className="truncate">{label}{propertyKeyframes.length === 0 ? null : <span className="ml-1 text-xs text-neutral-500">{propertyKeyframes.length}</span>}</span>
                <CommitInput
                  type="number"
                  step={step}
                  {...(min === undefined ? {} : { min })}
                  {...(max === undefined ? {} : { max })}
                  mono
                  className="px-2"
                  disabled={readOnly || inputBlockedByExport}
                  {...(!readOnly && inputBlockedByExport && blockTooltip !== undefined ? { title: blockTooltip } : {})}
                  value={value}
                  onCommit={commitNumber((nextValue) => propertyKeyframes.length === 0
                    ? { ...clip, transform: { ...clip.transform, [property]: nextValue } }
                    : upsertClipKeyframe(clip, property, localTime, nextValue, globalThis.crypto.randomUUID(), fps))}
                  aria-label={label}
                />
                <Button
                  variant="secondary"
                  size="xs"
                  icon
                  className={cn(
                    'size-7 rounded-sm border-divider',
                    current !== null && 'border-accent-300 bg-accent-100 text-accent-700 hover:not-disabled:bg-accent-100',
                  )}
                  disabled={readOnly || buttonBlockedByExport}
                  {...(!readOnly && buttonBlockedByExport && blockTooltip !== undefined
                    ? { disabledReason: blockTooltip, title: blockTooltip }
                    : {})}
                  aria-label={current === null ? t`在播放头添加 ${label} 关键帧` : t`删除播放头的 ${label} 关键帧`}
                  onClick={() => commit(current === null
                    ? upsertClipKeyframe(clip, property, localTime, value, globalThis.crypto.randomUUID(), fps)
                    : removeClipKeyframe(clip, property, localTime, fps))}
                >
                  <Diamond className="size-3" fill={current === null ? 'none' : 'currentColor'} aria-hidden="true" />
                </Button>
              </div>
            );
          })}
          {visualProperties.some(({ property }) => transformAnimationBlockReason(clip, property) !== null)
            ? <p className="mt-2 text-xs text-neutral-500"><Trans>FFmpeg 导出不支持将缩放动画与旋转同时用于同一片段。</Trans></p>
            : null}
        </section>
      )}
    </>
  );
}
