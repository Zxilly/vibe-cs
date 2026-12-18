import { Trans } from '@lingui/react/macro';
import { Link2 } from 'lucide-react';
import { useMemo, type RefObject } from 'react';

import { useDemoPreviewThumbnailFetcher } from '../../../data/demos';
import { useNativeShell } from '../../../data/nativeShell';
import { cn } from '../../../design/primitives';
import type { TimeScale } from '../../../design/timeline/timeScale';
import type { TimelineClip } from '../../../shared/desktop/dto';
import type { TimelineClipChange } from '../timelineChangeProjection';
import { TimelineFilmstrip, type DemoFilmstripSource } from '../TimelineFilmstrip';
import { TimelineGainControl } from './TimelineGainControl';
import { TimelineClipWaveform } from './TimelineTrackAudio';
import { TimelineTransitionControls } from './TimelineTransitionControls';
import type {
  RenderedTrack,
  SelectedTimelineTransition,
  TimelineClipReplaceMode,
  TimelineDisplaySettings,
} from './types';

/**
 * Body of a clip with no media yet: an honest status and the placed duration, bottom-left, sized to the clip.
 * Never a waveform or picture stand-in, so planned clips read differently from recorded ones without fake content.
 */
function TimelinePlannedClipBody({ widthPx, durationSeconds, statusLabel }: {
  readonly widthPx: number;
  readonly durationSeconds: number;
  readonly statusLabel: string;
}) {
  if (widthPx < 48) return null;
  const duration = `${Number(durationSeconds.toFixed(1))}s`;
  const detail = widthPx >= 96 ? `${statusLabel} · ${duration}` : duration;
  return (
    <span
      className="pointer-events-none absolute inset-x-0 bottom-0 truncate px-1.5 pb-0.5 font-mono text-xs leading-4 text-accent-700"
      data-unrecorded-placeholder
    >{detail}</span>
  );
}

export function TimelineClipCellMedia({
  clip,
  visualClip,
  visualLeft,
  visualWidth,
  kind,
  bodyTop,
  statusLabel,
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
  /** Top of the clip body, below the name band when it is shown. */
  readonly bodyTop: number;
  /** Camera style for live Demo clips, availability for other media. */
  readonly statusLabel: string;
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
  const fetchDemoThumbnail = useDemoPreviewThumbnailFetcher();
  const demoPreview = useMemo<DemoFilmstripSource | null>(() => {
    if (streamAssetId !== null || visualClip.capture_intent === null || fetchDemoThumbnail === null) {
      return null;
    }
    return {
      captureIntent: visualClip.capture_intent,
      fetchThumbnail: fetchDemoThumbnail,
    };
  }, [fetchDemoThumbnail, streamAssetId, visualClip.capture_intent]);

  if (kind === 'audio') {
    return (
      <>
        {displaySettings.waveforms ? <TimelineClipWaveform widthPx={visualWidth} clip={visualClip} change={change} /> : null}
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
      <span
        className={cn(
          'pointer-events-none absolute inset-x-0 bottom-0 flex items-center truncate px-2 text-xs',
          kind === 'caption' && 'border-y-2 border-accent-400 bg-accent-100 font-medium text-accent-700',
        )}
        style={{ top: bodyTop }}
      >{bodyTop > 0 ? null : clip.name}</span>
    );
  }
  if (clip.material.kind === 'sequence') {
    return (
      <span className="pointer-events-none absolute inset-x-0 bottom-0 flex items-center truncate bg-accent-100 px-2 text-xs font-medium text-accent-700" style={{ top: bodyTop }}>
        <Trans>嵌套序列</Trans>{bodyTop > 0 ? null : <> · {clip.name}</>}
      </span>
    );
  }
  if (streamAssetId === null) {
    const showDemoFilmstrip = demoPreview !== null
      && displaySettings.thumbnailMode !== 'none'
      && trackHeight >= 48;
    return (
      <>
        {showDemoFilmstrip ? (
          <TimelineFilmstrip
            clip={visualClip}
            demoPreview={demoPreview}
            clipLeftPx={visualLeft}
            clipWidthPx={visualWidth}
            trackHeightPx={trackHeight}
            bodyTop={bodyTop}
            viewportStartPx={thumbnailWindowStartPx}
            viewportEndPx={thumbnailWindowEndPx}
            fps={fps}
            mediaSrc={shell.mediaSrc}
            mode={displaySettings.thumbnailMode}
          />
        ) : null}
        {showDemoFilmstrip ? (
          visualWidth >= 72 ? (
            <span
              className="pointer-events-none absolute bottom-1 left-1 z-10 max-w-[calc(100%-8px)] truncate rounded-sm border border-media-divider bg-media/80 px-1.5 font-mono text-xs leading-4 text-on-media"
              data-unrecorded-placeholder
            >{`${statusLabel} · ${Number(visualClip.placement.duration.toFixed(1))}s`}</span>
          ) : null
        ) : (
          <TimelinePlannedClipBody widthPx={visualWidth} durationSeconds={visualClip.placement.duration} statusLabel={statusLabel} />
        )}
      </>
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
        bodyTop={bodyTop}
        viewportStartPx={thumbnailWindowStartPx}
        viewportEndPx={thumbnailWindowEndPx}
        fps={fps}
        mediaSrc={shell.mediaSrc}
        mode={displaySettings.thumbnailMode}
      />}
      {clip.link_group_id === null || visualWidth < 40 ? null : <Link2 className="pointer-events-none absolute bottom-1 left-1 z-10 size-3 rounded-sm border border-media-divider bg-media/75 p-px text-on-media" aria-hidden="true" />}
    </>
  );
}
