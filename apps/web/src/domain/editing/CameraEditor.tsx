import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { createContext, useCallback, useContext, useState, type ReactNode } from 'react';
import { useProjectCameraPreview } from '../../data/projects';
import { Button, cn } from '../../design/primitives';
import type { FreeCameraInterpolation, TimelineClip } from '../../shared/desktop/dto';
import { sampleCameraAtTick } from '../scene3d/scene3dView/cameraMath';
import {
  applyFreeCameraInterpolation,
  effectiveFreeCameraInterpolation,
  evaluateFreeCameraPoseAtTick,
  poseFromSample,
  type FreeCameraControl,
  type FreeCameraKey,
} from '../scene3d/freeCamera';
import { CommitInput } from './CommitInput';
import { updateCaptureIntent } from './clipInspector/clipInspectorHelpers';
import { clipLocalTimeAtSourceTime, clipSourceTimeAtLocalTime } from './timelineInteraction';

interface Props {
  projectId: string;
  revision: number;
  clip: TimelineClip | null;
  activeId: string | undefined;
  disabled: boolean;
  playing?: boolean;
  time: number;
  replace: (clip: TimelineClip) => void;
  seek: (time: number) => void;
  onPause?: () => void;
  children: ReactNode;
}

function useEditor({ projectId, revision, clip, activeId, disabled, playing = false, time, replace, seek, onPause }: Props) {
  const [draft, setDraft] = useState<{ id: string; key: FreeCameraKey } | null>(null);
  const intent = clip?.capture_intent;
  const hasIntent = clip !== null && intent != null;
  const playheadInsideClip = clip !== null && clip.id === activeId && intent != null;
  const preview = useProjectCameraPreview(projectId, clip?.id ?? '', revision, { enabled: hasIntent }).data?.preview;
  const [observer, setObserver] = useState<{ id: string; revision: number; pose: FreeCameraKey } | null>(null);
  const clipId = clip?.id;
  const onObserverPose = useCallback((pose: FreeCameraKey | null) => {
    setObserver(clipId && pose ? { id: clipId, revision, pose } : null);
  }, [clipId, revision]);
  if (!clip || !intent) return null;

  const keys = intent.camera_keys;
  const interpolation = effectiveFreeCameraInterpolation(keys);
  const structuralDisabled = disabled && !playing;
  const seekToClip = () => {
    onPause?.();
    seek(clip.placement.start);
  };
  const saveKeys = (
    next: readonly FreeCameraKey[],
    options?: { readonly allowWhilePlaying?: boolean; readonly mode?: FreeCameraInterpolation },
  ) => {
    const blocked = options?.allowWhilePlaying ? structuralDisabled : disabled;
    if (!blocked && next.length > 0 && next.length <= 4093) {
      const mode = options?.mode ?? interpolation;
      const ordered = applyFreeCameraInterpolation(next.toSorted((a, b) => a.tick - b.tick), mode);
      replace(updateCaptureIntent(clip, { camera_style: 'free', camera_keys: ordered }));
    }
  };
  const setInterpolation = (mode: FreeCameraInterpolation) => {
    if (structuralDisabled || keys.length === 0 || mode === interpolation) return;
    onPause?.();
    saveKeys(keys, { allowWhilePlaying: true, mode });
  };

  if (!preview) {
    const canActivateWithoutPreview = !structuralDisabled && keys.length > 0;
    const freeDisabledReason = structuralDisabled
      ? t`当前轨道或项目为只读`
      : keys.length === 0
        ? t`正在加载镜头预演，请稍候…`
        : undefined;
    return {
      id: clip.id,
      hasPreview: false,
      pose: null,
      visible: keys,
      exact: undefined,
      disabled,
      structuralDisabled,
      playing,
      playheadInsideClip,
      canActivate: canActivateWithoutPreview,
      freeDisabledReason,
      interpolation,
      setInterpolation,
      control: undefined,
      go: () => seekToClip(),
      seekToClip,
      local: () => 0,
      keys,
      onObserverPose,
      activate: () => {
        if (!canActivateWithoutPreview) return;
        onPause?.();
        if (!playheadInsideClip) seek(clip.placement.start);
        saveKeys(keys, { allowWhilePlaying: true });
      },
      remove: () => {},
      move: () => false,
    };
  }

  const { startTick, endTick, tickRate, plan } = preview;
  const clampedSourceTime = playheadInsideClip
    ? clipSourceTimeAtLocalTime(clip, time - clip.placement.start)
    : clip.placement.source_in;
  const tick = Math.max(startTick, Math.min(endTick, Math.round(startTick + clampedSourceTime * tickRate)));
  const exact = playheadInsideClip ? keys.find((k) => k.tick === tick) : undefined;

  function poseAtTick(targetTick: number): FreeCameraKey | null {
    if (intent?.camera_style === 'free' && keys.length > 0) {
      const evaluated = evaluateFreeCameraPoseAtTick(keys, targetTick, tickRate);
      if (evaluated !== null) return evaluated;
    }
    const sample = sampleCameraAtTick(plan?.samples ?? null, null, targetTick);
    if (sample?.quaternion) {
      const [x, y, z] = sample.position;
      return poseFromSample({
        tick: targetTick,
        position: { x, y, z },
        timeSeconds: (targetTick - startTick) / tickRate,
        quaternion: [...sample.quaternion],
        fov: sample.fov,
      });
    }
    if (plan !== null || observer?.id !== clipId || observer?.revision !== revision
      || Math.round(observer.pose.tick) !== targetTick) return null;
    return { ...observer.pose, tick: targetTick };
  }

  const seedPose = poseAtTick(tick) ?? keys[0] ?? null;
  const live = playheadInsideClip && draft?.id === clip.id && draft.key.tick === tick ? draft.key : null;
  const pose = playheadInsideClip ? (live ?? poseAtTick(tick)) : null;
  const local = (at: number) => clipLocalTimeAtSourceTime(clip, (at - startTick) / tickRate);
  const visible = keys.filter((k) => {
    const seconds = (k.tick - startTick) / tickRate;
    return seconds >= clip.placement.source_in - 1e-6 && seconds <= clip.placement.source_out + 1e-6;
  });
  const go = (at: number) => {
    onPause?.();
    seek(clip.placement.start + local(at));
  };
  const commit = (key: FreeCameraKey) => {
    const targetTick = Math.round(key.tick);
    if (targetTick >= startTick && targetTick <= endTick) {
      saveKeys([...keys.filter((k) => k.tick !== targetTick), { ...key, tick: targetTick }]);
    }
  };
  const canActivate = !structuralDisabled && (keys.length > 0 || seedPose !== null);
  const freeDisabledReason = structuralDisabled
    ? t`当前轨道或项目为只读`
    : !canActivate
      ? t`请先将播放头移到此片段内以获取初始机位`
      : undefined;
  const control: FreeCameraControl | undefined = pose && playheadInsideClip && intent.camera_style === 'free' && !disabled
    ? { pose, previewing: live !== null, onPreview: (key) => setDraft(key ? { id: clip.id, key } : null), onCommit: commit }
    : undefined;

  return {
    id: clip.id,
    hasPreview: true,
    pose,
    visible,
    exact,
    disabled,
    structuralDisabled,
    playing,
    playheadInsideClip,
    canActivate,
    freeDisabledReason,
    interpolation,
    setInterpolation,
    control,
    go,
    seekToClip,
    local,
    keys,
    onObserverPose,
    activate: () => {
      if (!canActivate) return;
      onPause?.();
      if (!playheadInsideClip) seek(clip.placement.start);
      const nextKeys = keys.length > 0 ? keys : (seedPose !== null ? [seedPose] : []);
      if (nextKeys.length > 0) saveKeys(nextKeys, { allowWhilePlaying: true });
    },
    remove: () => saveKeys(keys.filter((k) => k.tick !== tick)),
    move: (at: number) => {
      const seconds = (at - startTick) / tickRate;
      if (!exact || !Number.isInteger(at) || at < startTick || at > endTick
        || seconds < clip.placement.source_in || seconds > clip.placement.source_out
        || keys.some((k) => k !== exact && k.tick === at)) return false;
      saveKeys(keys.map((k) => k === exact ? { ...k, tick: at } : k));
      go(at);
      return true;
    },
  };
}

type Editor = ReturnType<typeof useEditor>;
const Context = createContext<Editor>(null);
export function CameraEditorProvider(props: Props) {
  const editor = useEditor(props);
  return <Context.Provider value={editor}>{props.children}</Context.Provider>;
}
export function useCameraEditor(id: string) {
  const editor = useContext(Context);
  return editor?.id === id ? editor : null;
}

function FreeCameraInterpolationControl({
  value,
  disabled,
  onChange,
}: {
  readonly value: FreeCameraInterpolation;
  readonly disabled: boolean;
  readonly onChange: (mode: FreeCameraInterpolation) => void;
}) {
  const options: readonly { readonly mode: FreeCameraInterpolation; readonly label: string }[] = [
    { mode: 'linear', label: t`线性` },
    { mode: 'cubic', label: t`平滑曲线` },
  ];
  return (
    <div className="flex flex-col gap-1">
      <span className="text-xs text-neutral-600"><Trans>路径插值</Trans></span>
      <div className="grid grid-cols-2 gap-1" role="radiogroup" aria-label={t`路径插值`}>
        {options.map((option) => (
          <Button
            key={option.mode}
            size="xs"
            variant="ghost"
            role="radio"
            aria-checked={value === option.mode}
            disabled={disabled}
            className={cn(
              'h-7 rounded-sm border border-divider text-xs',
              value === option.mode && 'border-accent-300 bg-accent-100 text-accent-700 hover:not-disabled:bg-accent-100',
            )}
            onClick={() => onChange(option.mode)}
          >
            {option.label}
          </Button>
        ))}
      </div>
    </div>
  );
}

export function CameraFields({ editor }: { editor: Editor }) {
  if (!editor) return <p className="mt-2 text-xs text-neutral-500">{t`将播放头移到此片段，暂停后调整机位`}</p>;
  const {
    pose,
    control,
    exact,
    keys,
    visible,
    go,
    playheadInsideClip,
    playing,
    seekToClip,
    interpolation,
    setInterpolation,
    structuralDisabled,
  } = editor;
  const interpolationControl = (
    <FreeCameraInterpolationControl
      value={interpolation}
      disabled={structuralDisabled || keys.length === 0}
      onChange={setInterpolation}
    />
  );
  if (!pose) {
    return (
      <div className="mt-2 flex flex-col gap-2 text-xs">
        {interpolationControl}
        {visible.length > 0 && (
          <div className="flex max-h-24 flex-wrap items-center gap-1 overflow-auto">
            {visible.map((k) => (
              <Button key={k.tick} size="sm" variant="secondary" onClick={() => go(k.tick)}>
                {k.tick}
              </Button>
            ))}
          </div>
        )}
        <p className="text-neutral-500">
          {!playheadInsideClip
            ? t`播放头当前不在此片段内，定位后可调整机位`
            : playing
              ? t`暂停播放后可调整机位关键帧`
              : t`正在等待当前帧机位信息…`}
        </p>
        {!playheadInsideClip && (
          <Button size="sm" variant="secondary" onClick={seekToClip}>
            {t`定位到此片段`}
          </Button>
        )}
      </div>
    );
  }
  return <div className="mt-2 flex flex-col gap-2 text-xs">
    {interpolationControl}
    <div className="flex max-h-24 flex-wrap items-center gap-1 overflow-auto">
      {visible.map(k => <Button key={k.tick} size="sm" variant={exact === k ? 'primary' : 'secondary'}
        onClick={() => go(k.tick)}>{k.tick}</Button>)}
    </div>
    <div className="grid grid-cols-3 gap-1">
      {(['x','y','z','yaw','pitch','roll','fov'] as const).map(field => {
        const min = field === 'fov' ? 10 : field === 'pitch' ? -89.9 : -1000000;
        const max = field === 'fov' ? 170 : -min;
        const label = ({yaw:t`偏航`,pitch:t`俯仰`,roll:t`横滚`,x:'X',y:'Y',z:'Z',fov:'FOV'})[field];
        return <label className="min-w-0" key={field}>{label}
          <CommitInput type="number" mono ground="bg" className="px-1" step={0.1} min={min} max={max}
            aria-label={label} disabled={!control} value={Number(pose[field].toFixed(3))}
            onCommit={text => {
              const value = Number(text);
              if (!text.trim() || !Number.isFinite(value) || value < min || value > max) return t`范围为 ${min} 到 ${max}`;
              control?.onCommit({ ...pose, [field]: value });
              return true;
            }} />
        </label>;
      })}
      <label className="col-span-2">{t`关键帧 tick`}
        <CommitInput type="number" step={1} mono ground="bg" disabled={!control || !exact}
          value={pose.tick} aria-label={t`关键帧 tick`}
          onCommit={s => editor.move(Number(s)) || t`请选择片段内未占用的 tick`} />
      </label>
    </div>
    <div className="flex gap-2">
      <Button size="sm" variant="secondary" disabled={!control || !!exact || keys.length >= 4093}
        onClick={() => control?.onCommit(pose)}>{t`添加机位关键帧`}</Button>
      <Button size="sm" variant="secondary" disabled={!control || !exact || keys.length < 2}
        onClick={editor.remove}>{t`删除关键帧`}</Button>
    </div>
  </div>;
}
