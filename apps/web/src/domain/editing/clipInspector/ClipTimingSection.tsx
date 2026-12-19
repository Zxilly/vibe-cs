import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { Plus, Trash2 } from 'lucide-react';

import { Button, Checkbox, Slider, Surface, cn } from '../../../design/primitives';
import { formatTimelinePosition } from '../../../design/timeline';
import type { TimelineClip, TimelineTrack } from '../../../shared/desktop/dto';
import { CommitInput, type CommitResult } from '../CommitInput';
import {
  clipSourceTimeAtLocalTime,
  disableClipTimeRemapping,
  enableClipTimeRemapping,
  MAX_TIMELINE_CLIP_SPEED,
  MIN_TIMELINE_CLIP_SPEED,
  removeClipSpeedBoundary,
  setClipSpeedSegmentSpeed,
  splitClipSpeedSegment,
} from '../timelineInteraction';
import { stretchClipSpeed, trimClipSourcePoint } from './clipInspectorHelpers';

const SPEED_PRESETS = [0.5, 1, 1.5, 2] as const;

export function ClipTimingSection({
  clip,
  track,
  simpleMode = false,
  readOnly,
  readOnlyReason,
  fps,
  localTime,
  commit,
  commitNumber,
}: {
  readonly clip: TimelineClip;
  readonly track: TimelineTrack;
  readonly simpleMode?: boolean | undefined;
  readonly readOnly: boolean;
  readonly readOnlyReason: string | undefined;
  readonly fps: number;
  readonly localTime: number;
  readonly commit: (next: TimelineClip) => CommitResult;
  readonly commitNumber: (apply: (value: number) => TimelineClip) => (text: string) => CommitResult;
}) {
  const timingLocked = clip.speed_segments.length > 0 || clip.placement.frame_hold_source_time !== null;
  const mediaKind = typeof clip.metadata === 'object' && clip.metadata !== null && !Array.isArray(clip.metadata)
    && typeof clip.metadata.media_kind === 'string'
    ? clip.metadata.media_kind.toLowerCase()
    : '';
  const canTimeRemap = clip.text === null
    && track.kind !== 'text'
    && track.kind !== 'caption'
    && !mediaKind.startsWith('image');
  const speedBoundaryAtPlayhead = clip.speed_segments.some((segment) => (
    Math.abs(segment.start - localTime) <= 0.5 / fps || Math.abs(segment.end - localTime) <= 0.5 / fps
  ));
  const frameHoldDisabledReason = readOnlyReason
    ?? (clip.speed_segments.length > 0 ? t`请先在时间重映射中恢复恒定速度` : undefined);
  const enableTimeRemapDisabledReason = readOnlyReason
    ?? (clip.placement.reverse
      ? t`反向播放时不能启用时间重映射`
      : clip.placement.frame_hold_source_time !== null
        ? t`取消定格当前帧后才能启用时间重映射`
        : undefined);
  const addSpeedKeyframeDisabledReason = readOnlyReason
    ?? (localTime <= 0.5 / fps || localTime >= clip.placement.duration - 0.5 / fps
      ? t`请将播放头移至片段内部（避开首尾边缘）`
      : speedBoundaryAtPlayhead
        ? t`播放头位置已有速度关键帧`
        : undefined);

  const isTextOrImage = clip.text !== null || track.kind === 'text' || track.kind === 'caption' || mediaKind.startsWith('image');

  const advancedTimingControls = (
    <>
      <div className="grid grid-cols-1 gap-2 @min-[198px]/clip-inspector:grid-cols-2">
        {([
          ['source_in', t`源入点`],
          ['source_out', t`源出点`],
        ] as const).map(([field, label]) => (
          <label key={field} className="flex min-w-0 flex-col gap-1 text-xs">
            {label}
            <CommitInput
              aria-label={label}
              className="px-1.5 text-center"
              mono
              inputMode="numeric"
              placeholder="00:00:00:00"
              disabled={readOnly || timingLocked}
              value={formatTimelinePosition(clip.placement[field], fps, 'timecode')}
              onCommit={(text) => {
                const next = trimClipSourcePoint(clip, field, text, fps);
                return typeof next === 'string' ? next : commit(next);
              }}
            />
          </label>
        ))}
      </div>
      {clip.text !== null || track.kind === 'text' || track.kind === 'caption' ? null : (
        <div className={cn('mt-2 grid items-center gap-1', track.kind === 'audio' ? 'grid-cols-1' : 'grid-cols-2')}>
          <Checkbox
            size="sm"
            className="text-xs"
            checked={clip.placement.reverse}
            disabled={readOnly || clip.speed_segments.length > 0 || clip.placement.frame_hold_source_time !== null}
            onChange={(reverse) => commit({ ...clip, placement: { ...clip.placement, reverse } })}
          >
            <Trans>反向播放</Trans>
          </Checkbox>
          {track.kind === 'audio' ? null : (
            <Button
              size="sm"
              variant={clip.placement.frame_hold_source_time === null ? 'secondary' : 'primary'}
              disabled={frameHoldDisabledReason !== undefined}
              disabledReason={frameHoldDisabledReason}
              onClick={() => commit({
                ...clip,
                placement: {
                  ...clip.placement,
                  reverse: false,
                  frame_hold_source_time: clip.placement.frame_hold_source_time === null
                    ? clipSourceTimeAtLocalTime(clip, localTime)
                    : null,
                },
              })}
            >
              {clip.placement.frame_hold_source_time === null ? <Trans>定格当前帧</Trans> : <Trans>取消定格</Trans>}
            </Button>
          )}
        </div>
      )}
      {timingLocked ? (
        <p className="mt-1.5 text-xs text-neutral-500">
          {clip.speed_segments.length > 0
            ? <Trans>时间重映射已接管速度与入出点；恢复恒定速度后可重新编辑。</Trans>
            : <Trans>当前帧已定格；取消定格后可重新编辑入出点与速度。</Trans>}
        </p>
      ) : null}
      {!canTimeRemap ? null : (
        <section className="mt-2" aria-label={t`时间重映射`}>
          <div className="flex items-center gap-2">
            <h2 className="text-xs"><Trans>时间重映射</Trans></h2>
            {clip.speed_segments.length === 0 ? (
              <Button
                className="ml-auto"
                size="xs"
                variant="secondary"
                disabled={enableTimeRemapDisabledReason !== undefined}
                disabledReason={enableTimeRemapDisabledReason}
                onClick={() => commit(enableClipTimeRemapping(clip, globalThis.crypto.randomUUID()))}
              >
                <Trans>启用</Trans>
              </Button>
            ) : (
              <Button
                className="ml-auto"
                size="sm"
                variant="ghost"
                disabled={readOnly}
                disabledReason={readOnlyReason}
                onClick={() => commit(disableClipTimeRemapping(clip))}
              >
                <Trans>恢复恒定速度</Trans>
              </Button>
            )}
          </div>
          {clip.speed_segments.length === 0 ? null : (
            <>
              <Button
                className="mt-2 w-full"
                block
                size="xs"
                variant="secondary"
                disabled={addSpeedKeyframeDisabledReason !== undefined}
                disabledReason={addSpeedKeyframeDisabledReason}
                onClick={() => commit(splitClipSpeedSegment(
                  clip,
                  localTime,
                  globalThis.crypto.randomUUID(),
                  fps,
                ))}
              >
                <Plus className="size-3.5" aria-hidden="true" />
                <Trans>在播放头添加速度关键帧</Trans>
              </Button>
              <ol className="mt-2 list-none space-y-1.5">
                {clip.speed_segments.map((segment, index) => (
                  <Surface asChild tone="subtle" key={segment.id}>
                    <li
                      className="grid grid-cols-[minmax(0,1fr)_90px_28px] items-center gap-2 rounded-sm px-2 py-1.5"
                      data-speed-segment-id={segment.id}
                    >
                      <span className="min-w-0 truncate font-mono text-xs text-neutral-600">
                        {segment.start.toFixed(3)}–{segment.end.toFixed(3)}s
                      </span>
                      <label className="flex min-w-0 items-center gap-1 text-xs">
                        <span className="sr-only"><Trans>区间速度</Trans></span>
                        <CommitInput
                          type="number"
                          min={MIN_TIMELINE_CLIP_SPEED * 100}
                          max={MAX_TIMELINE_CLIP_SPEED * 100}
                          step={1}
                          mono
                          ground="bg"
                          className="flex-1 px-1.5 text-right"
                          aria-label={t`区间 ${index + 1} 速度百分比`}
                          disabled={readOnly}
                          value={Number((segment.speed * 100).toFixed(3))}
                          onCommit={commitNumber((value) => setClipSpeedSegmentSpeed(clip, segment.id, value / 100, fps))}
                        />
                        <span>%</span>
                      </label>
                      <Button
                        variant="ghost"
                        size="xs"
                        icon
                        className="size-7 rounded-sm text-fail-text hover:not-disabled:bg-fail-surface disabled:text-neutral-300"
                        aria-label={t`删除区间 ${index + 1} 前的速度关键帧`}
                        disabled={readOnly || index === 0}
                        onClick={() => commit(removeClipSpeedBoundary(clip, segment.id))}
                      >
                        <Trash2 className="size-3.5" aria-hidden="true" />
                      </Button>
                    </li>
                  </Surface>
                ))}
              </ol>
              <p className="mt-2 text-base text-neutral-500"><Trans>调整速度会改变片段时长，后续片段将随之移动。</Trans></p>
            </>
          )}
        </section>
      )}
    </>
  );

  return (
    <>
      {isTextOrImage ? null : (
        <div className="mb-2 flex flex-col gap-1.5">
          <div className="flex items-center justify-between text-xs">
            <span><Trans>常用倍速</Trans></span>
            <div className="flex items-center gap-1" role="group" aria-label={t`常用倍速`}>
              {SPEED_PRESETS.map((preset) => {
                const active = !clip.placement.reverse && Math.abs(clip.placement.speed - preset) < 0.01;
                return (
                  <Button
                    key={preset}
                    size="xs"
                    variant={active ? 'primary' : 'secondary'}
                    disabled={readOnly || timingLocked}
                    onClick={() => {
                      const next = stretchClipSpeed(clip, String(preset), fps);
                      if (typeof next !== 'string') commit(next);
                    }}
                  >
                    {`${preset}×`}
                  </Button>
                );
              })}
            </div>
          </div>
          <div className="flex flex-col gap-1 text-xs">
            <div className="flex items-center justify-between">
              <span><Trans>片段音量</Trans></span>
              <span className="font-mono tabular-nums text-neutral-600">{Math.round(clip.placement.volume * 100)}%</span>
            </div>
            <Slider
              aria-label={t`片段音量`}
              min={0}
              max={2}
              step={0.05}
              disabled={readOnly}
              value={clip.placement.volume}
              valueText={`${Math.round(clip.placement.volume * 100)}%`}
              onChange={(volume) => commit({ ...clip, placement: { ...clip.placement, volume } })}
            />
          </div>
        </div>
      )}
      <label className="grid grid-cols-[minmax(0,1fr)_minmax(68px,42%)] items-center gap-1 text-xs">
        <Trans>播放速度（倍）</Trans>
        <CommitInput
          aria-label={t`播放速度（倍）`}
          type="number"
          step={0.1}
          mono
          disabled={readOnly || timingLocked}
          value={Number(((clip.placement.reverse ? -1 : 1) * clip.placement.speed).toFixed(4))}
          onCommit={(text) => {
            const next = stretchClipSpeed(clip, text, fps);
            return typeof next === 'string' ? next : commit(next);
          }}
        />
      </label>
      <p className="mt-2 flex items-center justify-between gap-2 text-xs text-neutral-600">
        <Trans>时间轴时长</Trans>
        <span className="font-mono text-text">{formatTimelinePosition(clip.placement.duration, fps, 'timecode')}</span>
      </p>
      {simpleMode ? (
        <details className="mt-2 border-t border-divider pt-2" open={timingLocked}>
          <summary className="cursor-pointer select-none text-xs font-medium text-neutral-600 hover:text-text">
            <Trans>展开高级时间与重映射</Trans>
          </summary>
          <div className="mt-2">{advancedTimingControls}</div>
        </details>
      ) : (
        <div className="mt-2">{advancedTimingControls}</div>
      )}
    </>
  );
}
