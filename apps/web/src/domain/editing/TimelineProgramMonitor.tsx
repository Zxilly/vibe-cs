import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { LoaderCircle } from 'lucide-react';
import { useState } from 'react';

import { PooledCameraPreview } from './PooledCameraPreview';
import { evaluateTimelineAudioMix, timelineTrackAudible } from './timelineAudioMix';
import { TimelineAudioMonitor } from './TimelineAudioMonitor';
import { clipLocalTimeAtSourceTime, clipSourceTimeAtLocalTime } from './timelineInteraction';
import { PooledPreviewVideo } from './programMonitor/PooledPreviewVideo';
import {
  MulticamAnglePreviewVideo,
  PooledPreviewImage,
  ProgramTextOverlayView,
  RenderPreviewVideo,
} from './programMonitor/ProgramMediaOverlays';
import {
  advanceTimelineTransport,
  programPreviewStreamPath,
  programSourceStatus,
  timelineClipActiveAt,
  transportReachedBoundary,
} from './programMonitor/programMonitorHelpers';
import { materialLabel, ProgramTransportBar, type ProgramCanvasZoom } from './programMonitor/ProgramTransportBar';
import {
  EMPTY_DELIVERY_STATES,
  EMPTY_MEDIA_ASSETS,
  EMPTY_NESTED_SEQUENCE_MEDIA,
  EMPTY_RENDER_PREVIEWS,
  type PreviewSlot,
  type TimelineProgramMonitorProps,
} from './programMonitor/types';
import { useProgramMonitorPools } from './programMonitor/useProgramMonitorPools';

export {
  advanceTimelineTransport,
  programPreviewStreamPath,
  transportReachedBoundary,
  type TimelineProgramMonitorProps,
};

/**
 * Timeline-owned Program Monitor.
 *
 * The timeline is the only transport. This Module keeps the previous/current/
 * next media elements mounted by Timeline Clip identity, seeks the selected
 * source imperatively, and swaps the presented element only after the target
 * has decoded a frame. Clip changes therefore do not blank the visible monitor.
 */
export function TimelineProgramMonitor({
  showHeader = true,
  simpleMode = false,
  project,
  deliveryStateByClipId = EMPTY_DELIVERY_STATES,
  mediaAssetsById = EMPTY_MEDIA_ASSETS,
  useMediaProxies = false,
  renderPreviews = EMPTY_RENDER_PREVIEWS,
  nestedSequenceMediaByClipId = EMPTY_NESTED_SEQUENCE_MEDIA,
  timelineTimeSeconds,
  timeDisplayMode,
  selectedClipId,
  readOnly,
  playing,
  playbackRate,
  loopEnabled = false,
  rollingPreview,
  slidePreview,
  playbackRange,
  onTogglePlayback,
  onToggleLoop,
  onPlaybackRateChange,
  onShuttle,
  onStepFrame,
  onTimelineTimeChange,
  seekRevision = 0,
  onPlaybackEnd,
  onReplaceClip,
  multicamSwitchPending = false,
  onSwitchMulticamAngle,
}: TimelineProgramMonitorProps) {
  const pools = useProgramMonitorPools({
    project,
    deliveryStateByClipId,
    mediaAssetsById,
    useMediaProxies,
    renderPreviews,
    nestedSequenceMediaByClipId,
    timelineTimeSeconds,
    playing,
    playbackRate,
    rollingPreview,
    slidePreview,
    playbackRange,
    onTimelineTimeChange,
    onPlaybackEnd,
  });

  const {
    story,
    storyOutputEnabled,
    targetTimelineTime,
    transportStart,
    transportEnd,
    selected,
    selectedDeliveryState,
    activeRenderPreview,
    activeRenderPreviewSrc,
    renderPreviewPresented,
    setPresentedRenderPreviewId,
    targetId,
    previewOffsetSeconds,
    rolling,
    rollingPreviewKey,
    setRollingReadiness,
    slide,
    slidePreviewKey,
    setSlideReadiness,
    pooledMedia,
    cameraMedia,
    activeCameraKey,
    targetCameraKey,
    targetCameraKeyRef,
    presentedCamera,
    setPresentedCamera,
    targetMediaKey,
    presentedMediaKey,
    setPresentedMediaKey,
    setRetainedVideo,
    overlayMedia,
    overlayReadyIds,
    setOverlayReadyIds,
    imageMedia,
    imageReadyIds,
    setImageReadyIds,
    textOverlays,
    multicamMedia,
    hasProgramStage,
    readTimelineTime,
  } = pools;
  const [monitorVolume, setMonitorVolume] = useState(1);
  const [monitorMuted, setMonitorMuted] = useState(false);
  const [canvasZoom, setCanvasZoom] = useState<ProgramCanvasZoom>('fit');
  const monitorGain = monitorMuted ? 0 : monitorVolume;
  const handleVolumeChange = (nextVolume: number) => {
    const clamped = Math.min(1, Math.max(0, nextVolume));
    setMonitorVolume(clamped);
    if (clamped > 0 && monitorMuted) setMonitorMuted(false);
  };
  // A recorded take can stay mounted underneath a live 3D demo camera preview
  // for audio/clocking. Hide 2D transform handles whenever any 3D camera preview
  // (free, pov, orbit, etc.) is active on top.
  const showingCameraPreview = activeCameraKey !== null && presentedCamera?.key === activeCameraKey;

  return (
    <section
      data-program-monitor
      className="@container/program flex min-h-0 min-w-0 flex-col overflow-hidden border-r border-divider bg-bg fullscreen:bg-media"
      aria-label={t`视频预览`}
      data-monitor-selected-clip-id={selectedClipId ?? ''}
      data-monitor-target-clip-id={targetId ?? (targetCameraKey === null ? '' : selected?.id ?? '')}
      data-monitor-read-only={readOnly}
      data-monitor-playing={playing}
      data-monitor-duration={project.document.duration_seconds}
      data-monitor-playback-range={playbackRange === null ? '' : `${transportStart}:${transportEnd}`}
      data-monitor-mode={slide !== null ? 'slide' : rolling !== null ? 'rolling' : 'program'}
      data-monitor-rolling-left-clip-id={rollingPreview?.leftClipId ?? ''}
      data-monitor-rolling-right-clip-id={rollingPreview?.rightClipId ?? ''}
      data-monitor-slide-previous-clip-id={slidePreview?.previousClipId ?? ''}
      data-monitor-slide-clip-id={slidePreview?.clipId ?? ''}
      data-monitor-slide-next-clip-id={slidePreview?.nextClipId ?? ''}
      data-monitor-pool-size={pooledMedia.length}
      data-monitor-camera-pool-size={cameraMedia.length}
    >
      <TimelineAudioMonitor
        project={project}
        timelineTimeSeconds={targetTimelineTime}
        playing={playing}
        playbackRate={playbackRate}
        masterGain={monitorGain}
        masterMuted={monitorMuted}
      />
      {showHeader ? <header className="flex h-[var(--h-ctl-md)] flex-none items-center border-b border-divider bg-bg px-4 text-xs font-semibold text-text">
        {slide !== null ? <Trans>滑动编辑预览</Trans> : rolling !== null ? <Trans>滚动编辑预览</Trans> : <Trans>视频预览</Trans>}
      </header> : null}
      {!hasProgramStage ? (
        <div className="flex min-h-0 flex-1 flex-col bg-media">
          <div className="flex min-h-0 flex-1 flex-col items-center justify-center p-5 text-center text-on-media">
            <h2 className="font-heading text-2xl">{selected?.name ?? project.name}</h2>
            <p className="mt-2 max-w-md text-base text-on-media-muted">
              {selected !== null ? (
                materialLabel(selected, selectedDeliveryState)
              ) : project.document.tracks.some((track) => track.clips.length > 0) ? (
                <Trans>从时间轴选择一个片段</Trans>
              ) : (
                <Trans>从「项目素材」执行 Demo 选材、导入视频，或在 Agent 面板描述你的剪辑想法</Trans>
              )}
            </p>
          </div>
          <ProgramTransportBar
            simpleMode={simpleMode}
            title={selected?.name}
            sourceStatus={programSourceStatus(selected, selectedDeliveryState, targetCameraKey !== null, renderPreviewPresented)}
            playing={playing}
            playbackRate={playbackRate}
            fps={project.document.fps}
            timeDisplayMode={timeDisplayMode}
            timeSeconds={targetTimelineTime}
            loopEnabled={loopEnabled}
            volume={monitorVolume}
            muted={monitorMuted}
            canvasZoom={canvasZoom}
            onTogglePlayback={onTogglePlayback}
            onToggleLoop={onToggleLoop}
            onPlaybackRateChange={onPlaybackRateChange}
            onVolumeChange={handleVolumeChange}
            onToggleMute={() => setMonitorMuted((value) => !value)}
            onCanvasZoomChange={setCanvasZoom}
            onShuttle={onShuttle}
            onStepFrame={onStepFrame}
            durationSeconds={project.document.duration_seconds}
            onSeek={(seconds) => onTimelineTimeChange(seconds)}
          />
        </div>
      ) : (
        <div className="flex min-h-0 flex-1 flex-col bg-media">
          <div className="relative flex min-h-0 flex-1 items-center justify-center overflow-hidden" style={{ containerType: 'size' }}>
            <div
              className="relative max-h-full max-w-full overflow-hidden bg-media"
              style={{
                containerType: 'size',
                aspectRatio: `${project.document.width} / ${project.document.height}`,
                width: `min(100cqw, ${project.document.width / project.document.height * 100}cqh)`,
                height: `min(100cqh, ${project.document.height / project.document.width * 100}cqw)`,
                ...(canvasZoom === 'fit' ? {} : { transform: `scale(${canvasZoom})`, transformOrigin: 'center' }),
              }}
              aria-label={t`节目画布`}
              role="group"
              data-program-stage
              data-program-canvas-zoom={String(canvasZoom)}
            >
              {pooledMedia.map(({ clip, src, mediaKey, desired, role }) => {
                const rollingSide: PreviewSlot | null = rolling === null || role !== 'program'
                  ? null
                  : clip.id === rolling.left.id
                    ? 'left'
                    : clip.id === rolling.right.id
                      ? 'right'
                      : null;
                const slideSlot: PreviewSlot | null = slide === null
                  ? null
                  : clip.id === slide.previous.id && role === 'program'
                    ? 'slide-previous'
                    : clip.id === slide.clip.id && role === 'program'
                      ? 'slide-in'
                      : clip.id === slide.clip.id && role === 'trim'
                        ? 'slide-out'
                        : clip.id === slide.next.id && role === 'program'
                          ? 'slide-next'
                          : null;
                const previewSlot = slideSlot ?? rollingSide;
                const isTarget = slide !== null
                  ? slideSlot !== null
                  : rolling !== null
                    ? rollingSide !== null
                    : role === 'program' && clip.id === targetId && desired;
                const isPresented = renderPreviewPresented || !storyOutputEnabled
                  ? false
                  : slide !== null
                    ? slide.ready ? slideSlot !== null && desired : role === 'program' && mediaKey === presentedMediaKey
                    : rolling !== null
                      ? rolling.ready ? rollingSide !== null && desired : role === 'program' && mediaKey === presentedMediaKey
                      : role === 'program' && mediaKey === presentedMediaKey;
                const rollingDelta = rollingPreview === null ? 0 : targetTimelineTime - rollingPreview.editTime;
                const offset = previewSlot === 'left' && playbackRange !== null
                  ? Math.min(clip.placement.duration, Math.max(0, clip.placement.duration - 1 / project.document.fps + rollingDelta))
                  : previewSlot === 'right' && playbackRange !== null
                    ? Math.min(clip.placement.duration, Math.max(0, rollingDelta))
                    : previewSlot === 'left'
                      || previewSlot === 'slide-previous'
                      || previewSlot === 'slide-out'
                      ? Math.max(0, clip.placement.duration - 1 / project.document.fps)
                      : previewSlot === 'right'
                        || previewSlot === 'slide-in'
                        || previewSlot === 'slide-next'
                        ? 0
                        : isTarget ? previewOffsetSeconds : 0;
                const poolKey = `${mediaKey}:${role}`;
                const audioMix = story === null
                  ? { outputVolume: 0, clipPan: 0, trackPan: 0 }
                  : evaluateTimelineAudioMix(story, clip, clip.placement.start + offset);
                return (
                  <PooledPreviewVideo
                    key={poolKey}
                    clip={clip}
                    src={src}
                    poolRole={role}
                    fps={project.document.fps}
                    projectWidth={project.document.width}
                    projectHeight={project.document.height}
                    offsetSeconds={offset}
                    target={isTarget}
                    presented={isPresented}
                    previewSlot={(slide !== null ? slide.ready : rolling !== null ? rolling.ready : false) ? previewSlot : null}
                    playing={slide === null && rolling === null && playing && isTarget && isPresented}
                    editable={!showingCameraPreview && slide === null && rolling === null && role === 'program' && !playing && !readOnly && isTarget && isPresented && selectedClipId === clip.id}
                    transportRate={playbackRate}
                    readinessKey={slideSlot !== null
                      ? `slide:${slidePreviewKey}:${poolKey}`
                      : rollingSide !== null
                        ? `rolling:${rollingPreviewKey}:${poolKey}`
                        : `program:${targetId ?? ''}:${poolKey}`}
                    forceMuted={monitorMuted || story === null || !timelineTrackAudible(project, story)}
                    audioGain={audioMix.outputVolume * monitorGain}
                    clipPan={audioMix.clipPan}
                    trackPan={audioMix.trackPan}
                    onTimelineTimeChange={(sourceSeconds) => {
                      if (previewSlot !== null || role !== 'program') return;
                      const timelineSeconds = clip.placement.start + clipLocalTimeAtSourceTime(clip, sourceSeconds);
                      onTimelineTimeChange(Math.min(
                        clip.placement.start + clip.placement.duration,
                        Math.max(clip.placement.start, timelineSeconds),
                      ), 'playback');
                    }}
                    onEnded={() => {
                      const end = clip.placement.start + clip.placement.duration;
                      onTimelineTimeChange(end, 'playback');
                      if (end >= project.document.duration_seconds - 1 / project.document.fps) onPlaybackEnd();
                    }}
                    onReady={() => {
                      if (slideSlot !== null) {
                        setSlideReadiness((current) => {
                          const readyKeys = current.previewKey === slidePreviewKey ? current.readyKeys : new Set<string>();
                          return readyKeys.has(poolKey)
                            ? current
                            : { previewKey: slidePreviewKey, readyKeys: new Set([...readyKeys, poolKey]) };
                        });
                      } else if (rollingSide !== null) {
                        setRollingReadiness((current) => {
                          const readyKeys = current.previewKey === rollingPreviewKey ? current.readyKeys : new Set<string>();
                          return readyKeys.has(clip.id)
                            ? current
                            : { previewKey: rollingPreviewKey, readyKeys: new Set([...readyKeys, clip.id]) };
                        });
                      } else if (role === 'program' && clip.id === targetId && desired) {
                        setPresentedMediaKey(mediaKey);
                        // A Demo clip keeps its live scene on top; its take stays presented underneath for audio.
                        if (targetCameraKey === null) setPresentedCamera(null);
                        setRetainedVideo((current) => current?.mediaKey === mediaKey && current.clip === clip
                          ? current : { clip, src, mediaKey, desired: false });
                      }
                    }}
                    onReplaceClip={onReplaceClip}
                  />
                );
              })}
              {cameraMedia.map((entry) => <PooledCameraPreview key={entry.key} entry={entry}
                target={entry.key === activeCameraKey}
                recordedFallback={pooledMedia.some((item) => item.clip.id === entry.clip.id && item.desired)}
                presented={storyOutputEnabled && rolling === null && slide === null && entry.key === presentedCamera?.key}
                timelineTimeSeconds={targetTimelineTime} readTimelineTime={readTimelineTime}
                playing={playing} playbackRate={playbackRate} seekRevision={seekRevision}
                projectWidth={project.document.width} projectHeight={project.document.height}
                onReady={() => {
                  if (targetCameraKeyRef.current !== entry.key) return;
                  setPresentedCamera((current) => current?.key === entry.key ? current : entry);
                  if (targetMediaKey !== null) return;
                  setPresentedMediaKey(null);
                  setRetainedVideo(null);
                }}
                onUnavailable={() => {
                  // A recorded Demo clip falls back to its take when the replay cannot be projected.
                  if (targetCameraKeyRef.current === entry.key && targetMediaKey !== null) setPresentedCamera(null);
                }} />)}
              {overlayMedia.map(({ track, clip, src }) => {
                const active = timelineClipActiveAt(clip, targetTimelineTime);
                const poolKey = `${track.id}:${clip.id}`;
                const presented = !renderPreviewPresented && active && overlayReadyIds.has(poolKey);
                const audioMix = evaluateTimelineAudioMix(track, clip, targetTimelineTime);
                return (
                  <PooledPreviewVideo
                    key={poolKey}
                    clip={clip}
                    src={src}
                    poolRole="program"
                    fps={project.document.fps}
                    projectWidth={project.document.width}
                    projectHeight={project.document.height}
                    offsetSeconds={active ? targetTimelineTime - clip.placement.start : 0}
                    target={active}
                    presented={presented}
                    previewSlot={null}
                    playing={playing && presented}
                    editable={!playing && !readOnly && presented && selectedClipId === clip.id}
                    transportRate={playbackRate}
                    readinessKey={`overlay:${poolKey}`}
                    drivesTimeline={false}
                    forceMuted={monitorMuted || !timelineTrackAudible(project, track)}
                    audioGain={audioMix.outputVolume * monitorGain}
                    clipPan={audioMix.clipPan}
                    trackPan={audioMix.trackPan}
                    layer={1 + track.order}
                    trackId={track.id}
                    onTimelineTimeChange={() => {}}
                    onEnded={() => {}}
                    onReady={() => setOverlayReadyIds((current) => current.has(poolKey)
                      ? current
                      : new Set([...current, poolKey]))}
                    onReplaceClip={onReplaceClip}
                  />
                );
              })}
              {imageMedia.map(({ trackId, layer, clip, src }) => {
                const active = timelineClipActiveAt(clip, targetTimelineTime);
                const poolKey = `${trackId}:${clip.id}`;
                return (
                  <PooledPreviewImage
                    key={poolKey}
                    clip={clip}
                    src={src}
                    localTime={active ? targetTimelineTime - clip.placement.start : 0}
                    active={active}
                    presented={!renderPreviewPresented && active && imageReadyIds.has(poolKey)}
                    projectWidth={project.document.width}
                    projectHeight={project.document.height}
                    layer={layer}
                    trackId={trackId}
                    onReady={() => setImageReadyIds((current) => current.has(poolKey)
                      ? current
                      : new Set([...current, poolKey]))}
                  />
                );
              })}
              {renderPreviewPresented ? null : textOverlays.map((overlay) => (
                <ProgramTextOverlayView
                  key={overlay.clip.id}
                  overlay={overlay}
                  projectWidth={project.document.width}
                  projectHeight={project.document.height}
                />
              ))}
              {activeRenderPreview === null || activeRenderPreviewSrc === null ? null : (
                <RenderPreviewVideo
                  key={activeRenderPreview.job.id}
                  src={activeRenderPreviewSrc}
                  timelineTime={targetTimelineTime}
                  rangeStart={activeRenderPreview.job.range_start_seconds}
                  rangeEnd={activeRenderPreview.job.range_end_seconds}
                  fps={project.document.fps}
                  playing={playing}
                  playbackRate={playbackRate}
                  presented={renderPreviewPresented}
                  audioGain={monitorGain}
                  forceMuted={monitorMuted}
                  onReady={() => setPresentedRenderPreviewId(activeRenderPreview.job.id)}
                  onTimelineTimeChange={(seconds) => onTimelineTimeChange(seconds, 'playback')}
                />
              )}
              {multicamMedia.length < 2 ? null : (
                <aside className="absolute inset-y-2 right-2 z-[80] grid w-[38%] auto-rows-fr grid-cols-2 gap-1 rounded-sm bg-media/85 p-1 shadow-lg" aria-label={t`多机位视图`}>
                  {multicamMedia.map((angle) => (
                    <MulticamAnglePreviewVideo
                      key={`${angle.groupId}:${angle.angle}`}
                      src={angle.src}
                      sourceTime={clipSourceTimeAtLocalTime(angle.clip, targetTimelineTime - angle.clip.placement.start)}
                      fps={project.document.fps}
                      angle={angle.angle}
                      name={angle.name}
                      active={angle.active}
                      disabled={readOnly || multicamSwitchPending}
                      onSelect={() => onSwitchMulticamAngle?.(angle.groupId, angle.angle, targetTimelineTime)}
                    />
                  ))}
                </aside>
              )}
              {targetCameraKey !== null || selectedDeliveryState !== 'stale' ? null : (
                <span className="pointer-events-none absolute left-3 top-3 z-[60] rounded-sm border border-warn-border bg-warn-surface/95 px-2 py-1 text-xs font-medium text-warn-text shadow-sm">
                  <Trans>素材未就绪 · 当前显示可用帧</Trans>
                </span>
              )}
              {slide === null || !slide.ready ? null : (
                <div className="pointer-events-none absolute inset-x-0 top-0 z-50 grid grid-cols-4 border-b border-media-divider bg-media/85 text-xs text-on-media">
                  <span className="truncate px-1.5 py-1"><Trans>前 Out</Trans> · {slide.previous.name}</span>
                  <span className="truncate border-l border-media-divider px-1.5 py-1"><Trans>所选 In</Trans> · {slide.clip.name}</span>
                  <span className="truncate border-l border-media-divider px-1.5 py-1"><Trans>所选 Out</Trans> · {slide.clip.name}</span>
                  <span className="truncate border-l border-media-divider px-1.5 py-1"><Trans>后 In</Trans> · {slide.next.name}</span>
                </div>
              )}
              {slide !== null || rolling === null || !rolling.ready ? null : (
                <div className="pointer-events-none absolute inset-x-0 top-0 z-50 grid grid-cols-2 border-b border-media-divider bg-media/85 text-xs text-on-media">
                  <span className="truncate px-2 py-1"><Trans>出点</Trans> · {rolling.left.name}</span>
                  <span className="truncate border-l border-media-divider px-2 py-1"><Trans>入点</Trans> · {rolling.right.name}</span>
                </div>
              )}
            </div>
            {(activeRenderPreview !== null
              ? renderPreviewPresented
              : slide !== null ? slide.ready : rolling !== null ? rolling.ready : targetCameraKey !== null
                ? true : presentedMediaKey === targetMediaKey) ? null : (
              <span
                role="status"
                className="pointer-events-none absolute right-3 top-3 inline-flex items-center gap-1.5 rounded-full border border-media-divider bg-media/85 px-2.5 py-1 text-xs text-on-media"
              >
                <LoaderCircle className="size-3 animate-spin" aria-hidden="true" />
                <Trans>正在定位帧</Trans>
              </span>
            )}
          </div>
          <ProgramTransportBar
            simpleMode={simpleMode}
            title={slide !== null ? `${slide.previous.name} ← ${slide.clip.name} → ${slide.next.name}` : rolling !== null ? `${rolling.left.name} ↔ ${rolling.right.name}` : selected?.name}
            sourceStatus={slide !== null || rolling !== null ? null : programSourceStatus(selected, selectedDeliveryState, targetCameraKey !== null, renderPreviewPresented)}
            playing={playing}
            playbackRate={playbackRate}
            fps={project.document.fps}
            timeDisplayMode={timeDisplayMode}
            timeSeconds={playbackRange !== null && playing
              ? targetTimelineTime
              : slidePreview?.startTime ?? rollingPreview?.editTime ?? targetTimelineTime}
            loopEnabled={loopEnabled}
            volume={monitorVolume}
            muted={monitorMuted}
            canvasZoom={canvasZoom}
            onTogglePlayback={onTogglePlayback}
            onToggleLoop={onToggleLoop}
            onPlaybackRateChange={onPlaybackRateChange}
            onVolumeChange={handleVolumeChange}
            onToggleMute={() => setMonitorMuted((value) => !value)}
            onCanvasZoomChange={setCanvasZoom}
            onShuttle={onShuttle}
            onStepFrame={onStepFrame}
            durationSeconds={project.document.duration_seconds}
            onSeek={(seconds) => onTimelineTimeChange(seconds)}
          />
        </div>
      )}
    </section>
  );
}
