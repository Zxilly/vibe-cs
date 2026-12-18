import { t } from '@lingui/core/macro';
import { createContext, useCallback, useContext, useState, type ReactNode } from 'react';
import { useProjectCameraPreview } from '../../data/projects';
import { Button } from '../../design/primitives';
import type { TimelineClip } from '../../shared/desktop/dto';
import { sampleCameraAtTick } from '../scene3d/scene3dView/cameraMath';
import { poseFromSample, type FreeCameraControl, type FreeCameraKey } from '../scene3d/freeCamera';
import { CommitInput } from './CommitInput';
import { updateCaptureIntent } from './clipInspector/clipInspectorHelpers';
import { clipLocalTimeAtSourceTime, clipSourceTimeAtLocalTime } from './timelineInteraction';

interface Props {
  projectId: string;
  revision: number;
  clip: TimelineClip | null;
  activeId: string | undefined;
  disabled: boolean;
  time: number;
  replace: (clip: TimelineClip) => void;
  seek: (time: number) => void;
  children: ReactNode;
}

function useEditor({ projectId, revision, clip, activeId, disabled, time, replace, seek }: Props) {
  const [draft, setDraft] = useState<{ id: string; key: FreeCameraKey } | null>(null);
  const intent = clip?.capture_intent;
  const active = clip?.id === activeId && intent != null;
  const preview = useProjectCameraPreview(projectId, clip?.id ?? '', revision, { enabled: active }).data?.preview;
  const [observer, setObserver] = useState<{ id: string; revision: number; pose: FreeCameraKey } | null>(null);
  const clipId = clip?.id;
  const onObserverPose = useCallback((pose: FreeCameraKey | null) => {
    setObserver(clipId && pose ? { id: clipId, revision, pose } : null);
  }, [clipId, revision]);
  if (!clip || !intent || !active || !preview) return null;
  const { startTick, endTick, tickRate, plan } = preview;
  const tick = Math.max(startTick, Math.min(endTick, Math.round(startTick +
    clipSourceTimeAtLocalTime(clip, time - clip.placement.start) * tickRate)));
  const keys = intent.camera_keys;
  const exact = keys.find(k => k.tick === tick);
  function currentPose() {
    if (intent?.camera_style === 'free' && exact) return exact;
    const sample = sampleCameraAtTick(plan?.samples ?? null, null, tick);
    if (sample?.quaternion) {
      const [x, y, z] = sample.position;
      return poseFromSample({ tick, position: { x, y, z }, timeSeconds: (tick - startTick) / tickRate,
        quaternion: [...sample.quaternion], fov: sample.fov });
    }
    if (plan !== null || observer?.id !== clipId || observer?.revision !== revision ||
        Math.round(observer.pose.tick) !== tick) return null;
    return { ...observer.pose, tick };
  }
  const live = draft?.id === clip.id && draft.key.tick === tick ? draft.key : null;
  const pose = live ?? currentPose();
  const local = (at: number) => clipLocalTimeAtSourceTime(clip, (at - startTick) / tickRate);
  const visible = keys.filter(k => {
    const seconds = (k.tick - startTick) / tickRate;
    return seconds >= clip.placement.source_in && seconds < clip.placement.source_out;
  });
  const go = (at: number) => seek(clip.placement.start + local(at));
  const save = (next: FreeCameraKey[]) => {
    if (!disabled && next.length > 0 && next.length <= 4093) {
      replace(updateCaptureIntent(clip, { camera_style: 'free', camera_keys: next.toSorted((a,b) => a.tick - b.tick) }));
    }
  };
  const commit = (key: FreeCameraKey) => {
    if (key.tick === tick) save([...keys.filter(k => k.tick !== tick), key]);
  };
  const control: FreeCameraControl | undefined = pose && intent.camera_style === 'free' && !disabled
    ? { pose, previewing: live !== null, onPreview: key => setDraft(key ? { id: clip.id, key } : null), onCommit: commit } : undefined;
  return { id: clip.id, pose, visible, exact, disabled, control, go, local, keys, onObserverPose,
    activate: () => { if (pose) save(keys.length ? keys : [pose]); },
    remove: () => save(keys.filter(k => k.tick !== tick)),
    move: (at: number) => {
      const seconds = (at - startTick) / tickRate;
      if (!exact || !Number.isInteger(at) || at < startTick || at > endTick ||
          seconds < clip.placement.source_in || seconds >= clip.placement.source_out ||
          keys.some(k => k !== exact && k.tick === at)) return false;
      save(keys.map(k => k === exact ? { ...k, tick: at } : k));
      go(at);
      return true;
    } };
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

export function CameraFields({ editor }: { editor: Editor }) {
  if (!editor?.pose) return <p className="mt-2 text-xs">{t`将播放头移到此片段，暂停后调整机位`}</p>;
  const { pose, control, exact, keys, visible, go } = editor;
  return <div className="mt-2 flex flex-col gap-2 text-xs">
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
