import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { Trash2 } from 'lucide-react';
import type { ReactNode } from 'react';

import { Button, Checkbox } from '../../design/primitives';
import type { TimelineClip, TimelineTrack } from '../../shared/desktop/dto';
import { ClipCaptureAndTextSection } from './clipInspector/ClipCaptureAndTextSection';
import { ClipEffectsAndTransitionsSection } from './clipInspector/ClipEffectsAndTransitionsSection';
import { parseInspectorNumber } from './clipInspector/clipInspectorHelpers';
import { ClipKeyframesAndTransformSection } from './clipInspector/ClipKeyframesAndTransformSection';
import { ClipTimingSection } from './clipInspector/ClipTimingSection';
import type { CommitResult } from './CommitInput';
import { isSupportedEditorEffectKind } from './effectEditing';
import { clipLocalTimeAtTimeline } from './keyframeEditing';
import { sameTimelineClip } from './timelineEditing';

export function ClipInspector({
  selected,
  readOnly,
  timelineTimeSeconds,
  fps,
  onSeek,
  onReplace,
  onDelete,
  cameraPreview,
}: {
  readonly selected: { readonly track: TimelineTrack; readonly clip: TimelineClip } | null;
  readonly readOnly: boolean;
  readonly timelineTimeSeconds: number;
  readonly fps: number;
  readonly onSeek: (seconds: number) => void;
  readonly onReplace: (clip: TimelineClip) => void;
  readonly onDelete?: ((clipId: string) => void) | undefined;
  readonly cameraPreview: ReactNode;
}) {
  if (selected === null) {
    return <aside className="flex items-center justify-center border-l border-divider p-5 text-base text-neutral-600"><Trans>选择片段后编辑</Trans></aside>;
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
  const readOnlyReason = readOnly ? t`当前片段只读，请先结束 Agent 编辑或解锁轨道` : undefined;

  return (
    <div key={clip.id} className="@container/clip-inspector min-h-0">
      {readOnly ? <p role="status" className="mb-3 text-base text-neutral-600"><Trans>当前片段只读，请先结束 Agent 编辑或解锁轨道。</Trans></p> : null}
      {hasUnsupportedEnabledEffect ? <p role="status" className="mb-3 text-base text-fail-text"><Trans>请先停用不支持的效果，再修改片段。</Trans></p> : null}
      <ClipTimingSection
        clip={clip}
        track={selected.track}
        readOnly={readOnly}
        readOnlyReason={readOnlyReason}
        fps={fps}
        localTime={localTime}
        commit={commit}
        commitNumber={commitNumber}
      />
      <ClipCaptureAndTextSection
        clip={clip}
        readOnly={readOnly}
        readOnlyReason={readOnlyReason}
        cameraPreview={cameraPreview}
        commit={commit}
        commitNumber={commitNumber}
      />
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
      <ClipEffectsAndTransitionsSection
        clip={clip}
        track={selected.track}
        readOnly={readOnly}
        fps={fps}
        commit={commit}
        commitNumber={commitNumber}
      />
      <Checkbox
        size="sm"
        className="mt-3 text-xs"
        disabled={readOnly}
        checked={clip.placement.enabled}
        onChange={(enabled) => commit({ ...clip, placement: { ...clip.placement, enabled } })}
      >
        <Trans>启用片段</Trans>
      </Checkbox>
      {onDelete === undefined ? null : (
        <div className="mt-4 border-t border-divider pt-3">
          <Button
            block
            size="sm"
            variant="danger"
            disabled={readOnly}
            disabledReason={readOnlyReason}
            onClick={() => onDelete(clip.id)}
          >
            <Trash2 className="size-3.5" aria-hidden="true" />
            <Trans>删除片段</Trans>
          </Button>
        </div>
      )}
    </div>
  );
}
