import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { MousePointer2, Trash2 } from 'lucide-react';
import { lazy, Suspense, type ReactNode } from 'react';

import { Badge, Button, Checkbox } from '../../design/primitives';
import { formatTimelinePosition } from '../../design/timeline';
import type { TimelineClip, TimelineTrack } from '../../shared/desktop/dto';
import { ClipCaptureAndTextSection } from './clipInspector/ClipCaptureAndTextSection';
import { InspectorGroup } from './clipInspector/InspectorGroup';
import { parseInspectorNumber } from './clipInspector/clipInspectorHelpers';
import { ClipKeyframesAndTransformSection } from './clipInspector/ClipKeyframesAndTransformSection';
import { ClipTimingSection } from './clipInspector/ClipTimingSection';
import { CommitInput, type CommitResult } from './CommitInput';
import { isSupportedEditorEffectKind } from './effectEditing';
import { clipLocalTimeAtTimeline } from './keyframeEditing';
import { sameTimelineClip } from './timelineEditing';

const ClipEffectsAndTransitionsSection = lazy(async () => ({
  default: (await import('./clipInspector/ClipEffectsAndTransitionsSection')).ClipEffectsAndTransitionsSection,
}));

export function ClipInspector({
  selected,
  simpleMode = false,
  readOnly,
  timelineTimeSeconds,
  fps,
  onSeek,
  onReplace,
  onDelete,
  cameraPreview,
  emptyActions,
}: {
  readonly selected: { readonly track: TimelineTrack; readonly clip: TimelineClip } | null;
  readonly simpleMode?: boolean | undefined;
  readonly readOnly: boolean;
  readonly timelineTimeSeconds: number;
  readonly fps: number;
  readonly onSeek: (seconds: number) => void;
  readonly onReplace: (clip: TimelineClip) => void;
  readonly onDelete?: ((clipId: string) => void) | undefined;
  readonly cameraPreview: ReactNode;
  /** Real next steps offered when nothing is selected (agent, media, first clip). */
  readonly emptyActions?: ReactNode;
}) {
  if (selected === null) {
    return (
      <aside data-inspector-empty className="flex h-full min-h-0 flex-col items-center justify-center gap-2 overflow-auto p-5 text-center text-sm text-neutral-600">
        <span className="mb-1 grid size-11 place-items-center rounded-full bg-accent-100 text-accent-700" aria-hidden="true">
          <MousePointer2 className="size-5" />
        </span>
        <p className="text-sm font-semibold text-text"><Trans>选择片段后编辑</Trans></p>
        <p className="max-w-60 text-xs leading-5 text-neutral-500"><Trans>在时间轴或预览中选中一个片段，即可调整时间、变换与效果。</Trans></p>
        {emptyActions === undefined ? null : <div className="mt-2 flex w-full max-w-60 flex-col gap-1.5">{emptyActions}</div>}
        <dl className="mt-2 grid w-full max-w-60 grid-cols-[1fr_auto] items-center gap-x-2 gap-y-1.5 border-t border-divider pt-3 text-xs text-neutral-500">
          <dt><Trans>播放时间轴</Trans></dt><dd><kbd>Space</kbd></dd>
          <dt><Trans>切换时间轴吸附</Trans></dt><dd><kbd>S</kbd></dd>
          <dt><Trans>在播放头分割</Trans></dt><dd><kbd>Ctrl K</kbd></dd>
          <dt><Trans>撤销上一次剪辑</Trans></dt><dd><kbd>Ctrl Z</kbd></dd>
          <dt><Trans>打开命令面板</Trans></dt><dd><kbd>Ctrl Shift P</kbd></dd>
        </dl>
      </aside>
    );
  }
  const clip = selected.clip;
  // Every control writes one Human Edit through `onReplace`, the same Interface
  // the Timeline trim uses; Story ripple is applied behind it.
  const commit = (next: TimelineClip): CommitResult => {
    if (readOnly || sameTimelineClip(next, clip)) return false;
    if (next.effects.some((effect) => effect.enabled && !isSupportedEditorEffectKind(effect.kind))) {
      return t`请先停用不支持的效果`;
    }
    onReplace(next);
    return true;
  };
  const commitNumber = (apply: (value: number) => TimelineClip) => (text: string): CommitResult => {
    const value = parseInspectorNumber(text);
    return value === null ? t`请输入数字` : commit(apply(value));
  };
  const localTime = clipLocalTimeAtTimeline(clip, timelineTimeSeconds, fps);
  const hasUnsupportedEnabledEffect = clip.effects.some((effect) => effect.enabled && !isSupportedEditorEffectKind(effect.kind));
  const readOnlyReason = readOnly ? t`当前轨道已锁定，解锁轨道后才能修改片段` : undefined;

  const placement = clip.placement;
  const range = `${formatTimelinePosition(placement.start, fps, 'timecode')} – ${formatTimelinePosition(placement.start + placement.duration, fps, 'timecode')}`;
  const transitionCount = Object.values(clip.transitions).filter((transition) => transition !== null).length;
  const hasVisualEdits = clip.text === null;

  return (
    <div key={clip.id} data-clip-inspector className="@container/clip-inspector min-h-0">
      <header className="flex items-start gap-2 pb-2">
        <div className="min-w-0 flex-1">
          <CommitInput
            aria-label={t`名称`}
            disabled={readOnly}
            className="h-7 truncate border-transparent px-1 text-sm font-semibold hover:border-divider focus:border-accent-500"
            value={clip.name}
            onCommit={(text) => text.trim() === '' ? t`名称不能为空` : commit({ ...clip, name: text.trim() })}
          />
          <div className="mt-1 flex flex-wrap items-center gap-1.5 text-xs text-neutral-500">
            <Badge size="sm" variant="outline">{trackKindLabel(selected.track.kind)}</Badge>
            {placement.speed === 1 && !placement.reverse ? null : (
              <Badge size="sm" variant="accent">{`${placement.reverse ? '−' : ''}${placement.speed}×`}</Badge>
            )}
            {placement.enabled ? null : <Badge size="sm" variant="neutral"><Trans>已停用</Trans></Badge>}
            <span className="whitespace-nowrap font-mono tabular-nums">{range}</span>
          </div>
        </div>
        {onDelete === undefined ? null : (
          <Button
            size="xs"
            variant="ghost"
            icon
            className="shrink-0 rounded-sm text-fail-text hover:not-disabled:bg-fail-surface"
            aria-label={t`删除片段`}
            disabled={readOnly}
            disabledReason={readOnlyReason}
            onClick={() => onDelete(clip.id)}
          >
            <Trash2 className="size-3.5" aria-hidden="true" />
          </Button>
        )}
      </header>
      {readOnly ? (
        <p role="status" className="mb-3 rounded-md bg-neutral-100 px-2.5 py-2 text-xs text-neutral-600">
          <Trans>当前轨道已锁定，解锁轨道后才能修改片段。</Trans>
        </p>
      ) : null}
      {hasUnsupportedEnabledEffect ? <p role="status" className="mb-3 rounded-md bg-fail-surface px-2.5 py-2 text-xs text-fail-text"><Trans>请先停用不支持的效果，再修改片段。</Trans></p> : null}
      <InspectorGroup title={t`基础`}>
        <ClipTimingSection
          clip={clip}
          track={selected.track}
          simpleMode={simpleMode}
          readOnly={readOnly}
          readOnlyReason={readOnlyReason}
          fps={fps}
          localTime={localTime}
          commit={commit}
          commitNumber={commitNumber}
        />
        <Checkbox
          size="sm"
          className="mt-2 text-xs"
          disabled={readOnly}
          checked={placement.enabled}
          onChange={(enabled) => commit({ ...clip, placement: { ...placement, enabled } })}
        >
          <Trans>启用片段</Trans>
        </Checkbox>
      </InspectorGroup>
      {clip.capture_intent === null && clip.text === null ? null : (
        <InspectorGroup collapsible defaultOpen={clip.text !== null || simpleMode} title={clip.text === null ? t`镜头与运镜` : t`文字样式`}>
          <ClipCaptureAndTextSection
            clip={clip}
            simpleMode={simpleMode}
            readOnly={readOnly}
            readOnlyReason={readOnlyReason}
            cameraPreview={cameraPreview}
            commit={commit}
            commitNumber={commitNumber}
          />
        </InspectorGroup>
      )}
      <InspectorGroup
        collapsible
        title={simpleMode && clip.keyframes.length === 0 ? t`画面位置与缩放` : t`变换与关键帧`}
        summary={clip.keyframes.length === 0 ? undefined : clip.keyframes.length}
        defaultOpen={clip.keyframes.length > 0}
      >
        <ClipKeyframesAndTransformSection
          clip={clip}
          track={selected.track}
          readOnly={readOnly}
          fps={fps}
          localTime={localTime}
          onSeek={onSeek}
          commit={commit}
          commitNumber={commitNumber}
        />
      </InspectorGroup>
      {hasVisualEdits ? (
        <InspectorGroup
          collapsible
          title={t`效果与转场`}
          summary={clip.effects.length + transitionCount === 0 ? undefined : clip.effects.length + transitionCount}
          defaultOpen={clip.effects.length > 0 || transitionCount > 0}
        >
          <Suspense fallback={<div role="status" className="h-8 animate-pulse rounded-md bg-neutral-100" />}>
            <ClipEffectsAndTransitionsSection
              clip={clip}
              track={selected.track}
              readOnly={readOnly}
              fps={fps}
              commit={commit}
              commitNumber={commitNumber}
            />
          </Suspense>
        </InspectorGroup>
      ) : null}
    </div>
  );
}

function trackKindLabel(kind: TimelineTrack['kind']): string {
  switch (kind) {
    case 'video': return t`视频`;
    case 'overlay': return t`叠加`;
    case 'audio': return t`音频`;
    case 'text': return t`文字`;
    case 'caption': return t`字幕`;
    default: return kind;
  }
}
