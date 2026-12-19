import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import {
  BookmarkPlus,
  ChevronLeft,
  ChevronRight,
  CircleDashed,
  FileAudio2,
  Link2,
  MonitorPlay,
  Pause,
  Play,
} from 'lucide-react';
import { useEffect, useRef, useState } from 'react';

import { mediaAssetStreamPath } from '../../../data/mediaAssets';
import { useNativeShell } from '../../../data/nativeShell';
import { Drawer, Tooltip } from '../../../design/feedback';
import { Button, cn } from '../../../design/primitives';
import { DEFAULT_TIMELINE_MARKER_COLOR } from '../../../design/timeline';
import type { EditorMarker, MediaAsset, TimelineClip } from '../../../shared/desktop/dto';
import { MarkerEditorFields, normalizeEditorMarker } from '../MarkerEditorFields';
import { formatDuration, formatSourceTime } from './mediaWorkspaceHelpers';
import type { ProjectMediaItem, ProjectSourceRange } from './types';

export function SourceMonitor({ active, item, fps, sourceTime, sourceRange, busy, onSourceTimeChange, onSourceRangeChange, onReplaceAssetMarkers, onPreviewInProgram }: {
  readonly active: boolean;
  readonly item: ProjectMediaItem | null;
  readonly fps: number;
  readonly sourceTime: number;
  readonly sourceRange: ProjectSourceRange;
  readonly busy: boolean;
  readonly onSourceTimeChange: (seconds: number) => void;
  readonly onSourceRangeChange: (range: ProjectSourceRange) => void;
  readonly onReplaceAssetMarkers: (asset: MediaAsset, markers: readonly EditorMarker[]) => void;
  readonly onPreviewInProgram: (clip: TimelineClip) => void;
}) {
  const shell = useNativeShell();
  const [mountedAssets, setMountedAssets] = useState<readonly {
    readonly id: string;
    readonly kind: 'video' | 'audio' | 'image';
  }[]>([]);
  const [displayedAssetId, setDisplayedAssetId] = useState<string | null>(null);
  const [playing, setPlaying] = useState(false);
  const [markerDraft, setMarkerDraft] = useState<EditorMarker | null>(null);
  const mediaRefs = useRef(new Map<string, HTMLMediaElement>());
  const previewAssetId = item?.previewAssetId ?? null;
  const playbackTargetRef = useRef({ active, assetId: previewAssetId });
  // oxlint-disable-next-line react/refs -- latest-value ref for handlers and effects; render does not read it
  playbackTargetRef.current = { active, assetId: previewAssetId };
  useEffect(() => {
    if (active) return;
    for (const media of mediaRefs.current.values()) media.pause();
    // oxlint-disable-next-line react/set-state-in-effect -- stops playback when the workspace goes inactive, alongside pausing the media elements
    setPlaying(false);
  }, [active]);
  const duration = Math.max(0, item?.durationSeconds ?? 0);
  const frame = 1 / Math.max(1, fps);

  useEffect(() => {
    if (item !== null) return;
    for (const media of mediaRefs.current.values()) {
      if (!media.paused) media.pause();
    }
    // oxlint-disable-next-line react/set-state-in-effect -- keeps the asset-keyed preview pool in step with the previewed asset
    setMountedAssets([]);
    setDisplayedAssetId(null);
    setPlaying(false);
  }, [item]);

  useEffect(() => {
    if (previewAssetId === null) return;
    // oxlint-disable-next-line react/set-state-in-effect -- keeps the asset-keyed preview pool in step with the previewed asset
    setMountedAssets((current) => current.some((asset) => asset.id === previewAssetId)
      ? current
      : [
          ...current.filter((asset) => asset.id !== displayedAssetId).slice(-1),
          ...current.filter((asset) => asset.id === displayedAssetId),
          {
            id: previewAssetId,
            kind: item?.isStillImage === true ? 'image' : item?.kind === 'audio' ? 'audio' : 'video',
          },
        ]);
  }, [displayedAssetId, item?.isStillImage, item?.kind, previewAssetId]);

  useEffect(() => {
    for (const [assetId, media] of mediaRefs.current) {
      if (assetId !== previewAssetId) media.pause();
    }
    // oxlint-disable-next-line react/set-state-in-effect -- stops playback when the previewed asset changes, alongside pausing the other media elements
    setPlaying(false);
  }, [previewAssetId]);

  const seekLatest = () => {
    if (previewAssetId === null) return;
    const media = mediaRefs.current.get(previewAssetId);
    if (media === undefined || media.seeking || Math.abs(media.currentTime - sourceTime) <= 0.5 * frame) return;
    try {
      media.currentTime = sourceTime;
    } catch {
      // Metadata readiness events retry the same authoritative source playhead.
    }
  };
  useEffect(seekLatest, [frame, previewAssetId, sourceTime]);

  const togglePlayback = () => {
    if (!active || previewAssetId === null) return;
    const media = mediaRefs.current.get(previewAssetId);
    if (media === undefined) return;
    if (!media.paused) {
      media.pause();
      setPlaying(false);
      return;
    }
    if (media.currentTime < sourceRange.sourceIn || media.currentTime >= sourceRange.sourceOut - 0.5 * frame) {
      media.currentTime = sourceRange.sourceIn;
      onSourceTimeChange(sourceRange.sourceIn);
    }
    void media.play().then(() => {
      if (!playbackTargetRef.current.active || playbackTargetRef.current.assetId !== previewAssetId) {
        media.pause();
        return;
      }
      setPlaying(true);
    }).catch(() => setPlaying(false));
  };
  const stepFrame = (direction: -1 | 1) => {
    const next = Math.min(duration, Math.max(0, sourceTime + direction * frame));
    onSourceTimeChange(next);
  };
  const canMarkSourceRange = item !== null && duration >= frame;
  const sourceAsset = item?.sourceAsset ?? null;
  const sourceMarkers = sourceAsset?.markers ?? [];
  const editSourceMarker = () => {
    if (sourceAsset === null || busy) return;
    const existing = sourceMarkers.find((marker) => Math.abs(marker.time - sourceTime) <= 0.5 * frame);
    setMarkerDraft(existing === undefined ? {
      id: globalThis.crypto.randomUUID(),
      time: sourceTime,
      duration: 0,
      label: t`片段标记 ${sourceMarkers.length + 1}`,
      color: DEFAULT_TIMELINE_MARKER_COLOR,
      kind: 'comment',
      comment: '',
    } : { ...existing });
  };
  const markSourceIn = () => {
    const sourceIn = Math.min(duration - frame, Math.max(0, sourceTime));
    onSourceRangeChange({
      sourceIn,
      sourceOut: Math.min(duration, Math.max(sourceIn + frame, sourceRange.sourceOut)),
    });
  };
  const markSourceOut = () => {
    const sourceOut = Math.min(duration, Math.max(frame, sourceTime + frame));
    onSourceRangeChange({
      sourceIn: Math.max(0, Math.min(sourceRange.sourceIn, sourceOut - frame)),
      sourceOut,
    });
  };

  const selectedPreviewReady = previewAssetId !== null && displayedAssetId === previewAssetId;
  const playDisabledReason = item === null
    ? t`选择素材后才能播放`
    : item.sourceAsset?.metadata_status.status === 'unavailable'
      ? t`源文件不可用，重新定位后才能播放`
      : item.state === 'planned'
        ? t`3D 预演在节目监视器中播放`
        : item.isStillImage
          ? t`静态图片没有可播放的画面`
          : previewAssetId === null
            ? t`这个素材还没有可预览的媒体`
            : undefined;
  return (
    <>
      <div
        className="grid min-h-0 min-w-0 grid-cols-[minmax(0,1fr)] grid-rows-[minmax(0,1fr)_auto] bg-media focus:outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-accent"
        role="group"
        tabIndex={0}
        aria-label={t`源素材预览`}
        onKeyDown={(event) => {
          if (event.ctrlKey || event.metaKey || event.altKey) return;
          if (event.target instanceof HTMLInputElement && event.target.type !== 'range') return;
          if (event.target instanceof HTMLTextAreaElement) return;
          if (event.key.toLowerCase() === 'i') {
            event.preventDefault();
            if (canMarkSourceRange) markSourceIn();
          } else if (event.key.toLowerCase() === 'o') {
            event.preventDefault();
            if (canMarkSourceRange) markSourceOut();
          } else if (event.key === ' ') {
            if (event.target instanceof HTMLButtonElement) return;
            event.preventDefault();
            togglePlayback();
          }
        }}
      >
        <div className="relative min-h-0 overflow-hidden">
          {mountedAssets.map(({ id: assetId, kind }) => {
            const source = shell.mediaSrc(mediaAssetStreamPath(assetId));
            if (source === null) return null;
            const className = cn(
              'pointer-events-none absolute inset-0 size-full bg-media object-contain transition-opacity',
              displayedAssetId === assetId ? 'opacity-100' : 'opacity-0',
            );
            if (kind === 'image') {
              return (
                <img
                  key={assetId}
                  className={className}
                  src={source}
                  alt=""
                  draggable={false}
                  aria-hidden="true"
                  data-source-preview-asset-id={assetId}
                  data-source-preview-visible={displayedAssetId === assetId ? 'true' : 'false'}
                  onLoad={(event) => {
                    event.currentTarget.style.visibility = 'visible';
                    if (previewAssetId === assetId) setDisplayedAssetId(assetId);
                  }}
                  onError={(event) => { event.currentTarget.style.visibility = 'hidden'; }}
                />
              );
            }
            const MediaElement = kind === 'audio' ? 'audio' : 'video';
            return (
              <MediaElement
                key={assetId}
                ref={(element) => {
                  if (element === null) mediaRefs.current.delete(assetId);
                  else mediaRefs.current.set(assetId, element);
                }}
                className={kind === 'audio' ? 'hidden' : className}
                src={source}
                preload="auto"
                playsInline
                tabIndex={-1}
                aria-hidden="true"
                data-source-preview-asset-id={assetId}
                data-source-preview-visible={displayedAssetId === assetId ? 'true' : 'false'}
                onLoadedMetadata={seekLatest}
                onLoadedData={() => {
                  if (previewAssetId === assetId) {
                    setDisplayedAssetId(assetId);
                    seekLatest();
                  }
                }}
                onSeeked={seekLatest}
                onTimeUpdate={(event) => {
                  if (previewAssetId !== assetId) return;
                  const current = event.currentTarget.currentTime;
                  if (current >= sourceRange.sourceOut - 0.5 * frame) {
                    event.currentTarget.pause();
                    setPlaying(false);
                    onSourceTimeChange(sourceRange.sourceOut);
                    return;
                  }
                  onSourceTimeChange(current);
                }}
                onPause={() => {
                  if (previewAssetId === assetId) setPlaying(false);
                }}
              />
            );
          })}
          {item === null ? (
            <div className="absolute inset-0 grid place-items-center bg-media px-4 text-center text-base text-on-media-muted">
              <Trans>选择素材以预览源画面</Trans>
            </div>
          ) : item.sourceAsset?.metadata_status.status === 'unavailable' ? (
            <div className="absolute inset-0 grid place-items-center bg-fail-surface px-4 text-center text-base text-fail-text">
              <span>
                <Link2 className="mx-auto mb-2 size-8" strokeWidth={1.2} aria-hidden="true" />
                <span className="block"><Trans>源文件不可用</Trans></span>
                <span className="mt-1 block text-base text-fail-text"><Trans>重新定位后可继续预览和编辑。</Trans></span>
              </span>
            </div>
          ) : item.state === 'planned' ? (
            <div className="absolute inset-0 flex flex-col items-center justify-center gap-1 bg-media px-2 pt-6 text-center text-xs text-on-media-muted">
              <span className="inline-flex items-center gap-1.5"><CircleDashed className="size-4" strokeWidth={1.2} aria-hidden="true" /><Trans>3D 预演</Trans></span>
              {item.timelineClip === null ? null : (
                <Button variant="media" size="xs" onClick={() => { if (item.timelineClip !== null) onPreviewInProgram(item.timelineClip); }}>
                  <MonitorPlay className="size-3.5" aria-hidden="true" />
                  <Trans>在节目监视器预览</Trans>
                </Button>
              )}
            </div>
          ) : item.kind === 'audio' ? (
            <div className="pointer-events-none absolute inset-0 grid place-items-center bg-media text-on-media-muted">
              <FileAudio2 className="size-10" strokeWidth={1.2} aria-hidden="true" />
            </div>
          ) : selectedPreviewReady ? null : (
            <div className="absolute inset-0 grid place-items-center bg-media/45 px-4 text-center text-xs text-on-media-muted">
              <Trans>正在准备 {item.name}</Trans>
            </div>
          )}
          {item === null ? null : (
            <div className="absolute inset-x-0 top-0 flex items-center justify-between gap-2 bg-media/70 px-2 py-1 text-xs text-on-media">
              <span className="truncate">{item.name}</span>
              <span className="flex-none tabular-nums">{formatDuration(item.durationSeconds)}</span>
            </div>
          )}
        </div>
        <div className="border-t border-media-divider bg-media text-on-media">
          <div className="flex min-h-7 flex-wrap items-center justify-center gap-1">
            <Button variant="media" size="xs" icon className="border-transparent bg-transparent" aria-label={t`源素材上一帧`} disabled={item === null} onClick={() => stepFrame(-1)}><ChevronLeft className="size-3.5" aria-hidden="true" /></Button>
            <Tooltip content={playDisabledReason} wrap wrapFocusable={playDisabledReason !== undefined} wrapClassName="flex-none">
              <Button variant="media" size="xs" icon className="border-transparent bg-transparent" aria-label={playing ? t`暂停源素材` : t`播放源素材`} disabled={playDisabledReason !== undefined} onClick={togglePlayback}>{playing ? <Pause className="size-3.5" aria-hidden="true" /> : <Play className="size-3.5" aria-hidden="true" />}</Button>
            </Tooltip>
            <Button variant="media" size="xs" icon className="border-transparent bg-transparent" aria-label={t`源素材下一帧`} disabled={item === null} onClick={() => stepFrame(1)}><ChevronRight className="size-3.5" aria-hidden="true" /></Button>
            <span className="ml-1 whitespace-nowrap font-mono text-xs">{formatSourceTime(sourceTime)}</span>
            <Button variant="media" size="xs" icon className="ml-auto border-transparent bg-transparent" aria-label={t`在源播放头添加或编辑片段标记`} disabled={sourceAsset === null || busy || duration <= 0} onClick={editSourceMarker}><BookmarkPlus className="size-3.5" aria-hidden="true" /></Button>
            <Button variant="media" size="xs" className="border-transparent bg-transparent px-1.5 font-mono" aria-label={t`标记源入点`} disabled={!canMarkSourceRange} onClick={markSourceIn}>I</Button>
            <Button variant="media" size="xs" className="border-transparent bg-transparent px-1.5 font-mono" aria-label={t`标记源出点`} disabled={!canMarkSourceRange} onClick={markSourceOut}>O</Button>
            <Button variant="media" size="xs" className="mr-1 border-transparent bg-transparent px-1.5" aria-label={t`清除源入出点`} disabled={item === null} onClick={() => onSourceRangeChange({ sourceIn: 0, sourceOut: duration })}>×</Button>
          </div>
          <div className="relative h-6">
            <div className="pointer-events-none absolute inset-x-2 top-2 h-2 overflow-visible bg-neutral-700">
              <span
                className="absolute inset-y-0 bg-accent-500/75"
                style={{
                  left: `${duration <= 0 ? 0 : sourceRange.sourceIn / duration * 100}%`,
                  width: `${duration <= 0 ? 0 : (sourceRange.sourceOut - sourceRange.sourceIn) / duration * 100}%`,
                }}
              />
              <span
                className="absolute -bottom-1 -top-1 w-px bg-neutral-50"
                style={{ left: `${duration <= 0 ? 0 : sourceTime / duration * 100}%` }}
              />
            </div>
            {sourceMarkers.map((marker) => (
              <Button
                key={marker.id}
                variant="media"
                size="xs"
                className="absolute top-0 z-20 h-3 min-w-0 rounded-none border border-neutral-950/60 p-0"
                style={{
                  left: `${duration <= 0 ? 0 : marker.time / duration * 100}%`,
                  width: marker.duration > 0
                    ? `${duration <= 0 ? 0 : marker.duration / duration * 100}%`
                    : 2,
                  backgroundColor: marker.color,
                }}
                aria-label={t`片段标记 ${marker.label} ${formatSourceTime(marker.time)}`}
                title={[
                  marker.label,
                  formatSourceTime(marker.time),
                  ...(marker.duration > 0 ? [t`持续 ${formatSourceTime(marker.duration)}`] : []),
                  ...(marker.comment.trim() === '' ? [] : [marker.comment.trim()]),
                ].join(' · ')}
                onClick={() => onSourceTimeChange(marker.time)}
                onDoubleClick={() => {
                  if (!busy) setMarkerDraft({ ...marker });
                }}
              />
            ))}
            <input
              type="range"
              className="absolute inset-0 z-10 size-full cursor-ew-resize opacity-0 disabled:cursor-default"
              min={0}
              max={Math.max(frame, duration)}
              step={frame}
              value={sourceTime}
              disabled={item === null}
              aria-label={t`源素材播放头`}
              aria-valuetext={formatSourceTime(sourceTime)}
              onChange={(event) => onSourceTimeChange(event.currentTarget.valueAsNumber)}
            />
          </div>
        </div>
      </div>
      <Drawer
        open={markerDraft !== null}
        title={<Trans>编辑片段标记</Trans>}
        description={markerDraft === null ? undefined : formatSourceTime(markerDraft.time)}
        width="standard"
        onClose={() => setMarkerDraft(null)}
        footer={markerDraft === null || sourceAsset === null ? undefined : (
          <>
            <Button
              size="sm"
              variant="danger"
              onClick={() => {
                onReplaceAssetMarkers(sourceAsset, sourceMarkers.filter((marker) => marker.id !== markerDraft.id));
                setMarkerDraft(null);
              }}
            >
              <Trans>删除片段标记</Trans>
            </Button>
            <Button
              size="sm"
              variant="primary"
              disabled={markerDraft.label.trim() === ''}
              onClick={() => {
                const marker = normalizeEditorMarker(markerDraft, duration, fps);
                onReplaceAssetMarkers(sourceAsset, sourceMarkers.some((candidate) => candidate.id === marker.id)
                  ? sourceMarkers.map((candidate) => candidate.id === marker.id ? marker : candidate)
                  : [...sourceMarkers, marker]);
                setMarkerDraft(null);
              }}
            >
              <Trans>保存片段标记</Trans>
            </Button>
          </>
        )}
      >
        {markerDraft === null ? <span /> : (
          <MarkerEditorFields marker={markerDraft} durationSeconds={duration} fps={fps} onChange={setMarkerDraft} />
        )}
      </Drawer>
    </>
  );
}
