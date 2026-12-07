import { Trans } from '@lingui/react/macro';
import { Clapperboard, Link2 } from 'lucide-react';
import type { RefObject } from 'react';

import { useNativeShell } from '../../../data/nativeShell';
import { cn } from '../../../design/primitives';
import type { TimeScale } from '../../../design/timeline/timeScale';
import type { TimelineClip } from '../../../shared/desktop/dto';
import type { TimelineClipChange } from '../timelineChangeProjection';
import { TimelineFilmstrip } from '../TimelineFilmstrip';
import { TimelineGainControl } from './TimelineGainControl';
import { TimelineClipWaveform } from './TimelineTrackAudio';
import { TimelineTransitionControls } from './TimelineTransitionControls';
import type {
  RenderedTrack,
  SelectedTimelineTransition,
  TimelineClipReplaceMode,
  TimelineDisplaySettings,
} from './types';

export function TimelineClipCellMedia({
  clip,
  visualClip,
  visualLeft,
  visualWidth,
  kind,
  streamAssetId,
  displaySettings,
  change,
  trackHeight,
  gainReadOnly,
  selected,
  localTime,
  fps,
  scale,
  selectedTransition,
  thumbnailWindowStartPx,
  thumbnailWindowEndPx,
  scrollLeftRef,
  onSelect,
  onSelectTransition,
  onInspect,
  onPreviewTransition,
  onClearPreview,
  onStopTransport,
  onDragAutoScroll,
  onReplace,
}: {
  readonly clip: TimelineClip;
  readonly visualClip: TimelineClip;
  readonly visualLeft: number;
  readonly visualWidth: number;
  readonly kind: RenderedTrack['kind'];
  readonly streamAssetId: string | null;
  readonly displaySettings: TimelineDisplaySettings;
  readonly change: TimelineClipChange | null;
  readonly trackHeight: number;
  readonly gainReadOnly: boolean;
  readonly selected: boolean;
  readonly localTime: number;
  readonly fps: number;
  readonly scale: TimeScale;
  readonly selectedTransition: SelectedTimelineTransition | null;
  readonly thumbnailWindowStartPx: number;
  readonly thumbnailWindowEndPx: number;
  readonly scrollLeftRef: RefObject<number>;
  readonly onSelect: (additive: boolean, range: boolean) => void;
  readonly onSelectTransition: (channel: 'video' | 'audio', edge: 'in' | 'out') => void;
  readonly onInspect: () => void;
  readonly onPreviewTransition: (clip: TimelineClip) => void;
  readonly onClearPreview: () => void;
  readonly onStopTransport: () => void;
  readonly onDragAutoScroll: (clientX: number | null, onScroll?: (scrollLeft: number) => void) => void;
  readonly onReplace: (clip: TimelineClip, mode: TimelineClipReplaceMode) => boolean;
}) {
  const shell = useNativeShell();

  if (kind === 'audio') {
    return (
      <>
        {displaySettings.waveforms ? <TimelineClipWaveform clip={clip} change={change} /> : null}
        <TimelineGainControl
          clip={clip}
          trackHeight={trackHeight}
          readOnly={gainReadOnly}
          selected={selected}
          localTime={localTime}
          fps={fps}
          onReplace={(replacement) => onReplace(replacement, 'volume')}
        />
        <TimelineTransitionControls
          clip={clip}
          channel="audio"
          scale={scale}
          fps={fps}
          readOnly={gainReadOnly}
          selected={selected}
          selectedEdge={selectedTransition?.channel === 'audio' ? selectedTransition.edge : null}
          onSelect={() => onSelect(false, false)}
          onSelectTransition={(edge) => onSelectTransition('audio', edge)}
          onInspect={onInspect}
          onPreview={onPreviewTransition}
          onClearPreview={onClearPreview}
          onStopTransport={onStopTransport}
          scrollLeftRef={scrollLeftRef}
          onDragAutoScroll={onDragAutoScroll}
          onReplace={(replacement) => onReplace(replacement, 'transition')}
        />
      </>
    );
  }
  if (kind === 'text' || kind === 'caption') {
    return (
      <span className={cn(
        'grid size-full place-items-center truncate px-2 text-xs',
        kind === 'caption' && 'border-y-2 border-accent-400 bg-accent-100 font-medium text-accent-700',
      )}>{clip.name}</span>
    );
  }
  if (clip.material.kind === 'sequence') {
    return (
      <span className="grid size-full place-items-center bg-accent-100 px-2 text-xs font-medium text-accent-700"><Trans>嵌套序列</Trans> · {clip.name}</span>
    );
  }
  if (streamAssetId === null) {
    return (
      <span className="flex size-full items-center justify-center overflow-hidden whitespace-nowrap bg-neutral-200/60 text-xs text-neutral-500" data-unrecorded-placeholder>
        {visualWidth >= 76 ? <Trans>未录制</Trans> : visualWidth >= 22 ? <Clapperboard className="size-3 shrink-0 opacity-50" aria-hidden="true" /> : null}
      </span>
    );
  }
  return (
    <>
      {displaySettings.thumbnailMode === 'none' ? null : <TimelineFilmstrip
        clip={visualClip}
        assetId={streamAssetId}
        clipLeftPx={visualLeft}
        clipWidthPx={visualWidth}
        trackHeightPx={trackHeight}
        viewportStartPx={thumbnailWindowStartPx}
        viewportEndPx={thumbnailWindowEndPx}
        fps={fps}
        mediaSrc={shell.mediaSrc}
        mode={displaySettings.thumbnailMode}
      />}
      {selected && visualWidth >= 64 ? <Clapperboard className="absolute left-1 top-1 size-3 rounded-sm border border-media-divider bg-media/75 p-px text-on-media" aria-hidden="true" /> : null}
      {clip.link_group_id === null ? null : <Link2 className="absolute right-1 top-1 size-3 rounded-sm border border-media-divider bg-media/75 p-px text-on-media" aria-hidden="true" />}
    </>
  );
}
