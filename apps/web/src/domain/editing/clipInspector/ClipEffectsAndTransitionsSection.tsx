import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { ChevronDown, ChevronUp, Plus, Trash2 } from 'lucide-react';
import { useState } from 'react';

import { Button, Checkbox, NativeSelect, Surface } from '../../../design/primitives';
import type { EditorTransitionKind, TimelineClip, TimelineTrack } from '../../../shared/desktop/dto';
import { CommitInput, type CommitResult } from '../CommitInput';
import {
  createEditorEffect,
  EDITOR_EFFECT_SCHEMAS,
  editorEffectParameter,
  isSupportedEditorEffectKind,
  moveEditorEffect,
  setEditorEffectParameter,
  type SupportedEditorEffectKind,
} from '../effectEditing';
import { snapTimeToFrame } from '../timelineInteraction';
import { effectLabel, effectParameterLabel } from './clipInspectorHelpers';

export function ClipEffectsAndTransitionsSection({
  clip,
  track,
  readOnly,
  fps,
  commit,
  commitNumber,
}: {
  readonly clip: TimelineClip;
  readonly track: TimelineTrack;
  readonly readOnly: boolean;
  readonly fps: number;
  readonly commit: (next: TimelineClip) => CommitResult;
  readonly commitNumber: (apply: (value: number) => TimelineClip) => (text: string) => CommitResult;
}) {
  const [effectKind, setEffectKind] = useState<SupportedEditorEffectKind>('color_adjust');

  return (
    <>
      {clip.text === null && (track.kind === 'video' || track.kind === 'overlay') ? (
        <section className="mt-4 border-t border-divider pt-3" aria-label={t`效果`}>
          <div className="flex items-center gap-2">
            <h2 className="text-xs font-semibold"><Trans>效果</Trans> <span className="text-xs text-neutral-500">{clip.effects.length}</span></h2>
            <NativeSelect
              size="sm"
              className="ml-auto h-7 w-auto min-w-0 text-xs"
              aria-label={t`添加效果类型`}
              disabled={readOnly}
              value={effectKind}
              onChange={(event) => setEffectKind(event.currentTarget.value as SupportedEditorEffectKind)}
            >
              <option value="color_adjust"><Trans>颜色调整</Trans></option>
              <option value="grayscale"><Trans>黑白</Trans></option>
              <option value="blur"><Trans>模糊</Trans></option>
            </NativeSelect>
            <Button
              variant="secondary"
              size="xs"
              icon
              className="size-7 rounded-sm border-divider"
              aria-label={t`添加效果`}
              disabled={readOnly}
              onClick={() => commit({ ...clip, effects: [...clip.effects, createEditorEffect(effectKind, globalThis.crypto.randomUUID())] })}
            ><Plus className="size-3.5" aria-hidden="true" /></Button>
          </div>
          <ol className="mt-2 list-none space-y-2">
            {clip.effects.map((effect, index) => {
              const supportedKind = isSupportedEditorEffectKind(effect.kind) ? effect.kind : null;
              const schema = supportedKind === null ? [] : EDITOR_EFFECT_SCHEMAS[supportedKind];
              return (
                <Surface asChild tone="subtle" key={effect.id}>
                  <li className="rounded-md p-2">
                    <div className="flex items-center gap-2">
                      <Checkbox
                        size="sm"
                        aria-label={t`启用效果 ${effectLabel(effect.kind)}`}
                        disabled={readOnly}
                        checked={effect.enabled}
                        onChange={(enabled) => commit({
                          ...clip,
                          effects: clip.effects.map((candidate) => candidate.id === effect.id
                            ? { ...candidate, enabled }
                            : candidate),
                        })}
                      />
                      <span className="min-w-0 flex-1 truncate text-xs font-medium">{effectLabel(effect.kind)}</span>
                      <Button variant="ghost" size="xs" icon className="rounded-sm hover:not-disabled:bg-neutral-200" aria-label={t`上移效果 ${effectLabel(effect.kind)}`} disabled={readOnly || index === 0} onClick={() => commit({ ...clip, effects: moveEditorEffect(clip.effects, effect.id, -1) })}><ChevronUp className="size-3" aria-hidden="true" /></Button>
                      <Button variant="ghost" size="xs" icon className="rounded-sm hover:not-disabled:bg-neutral-200" aria-label={t`下移效果 ${effectLabel(effect.kind)}`} disabled={readOnly || index === clip.effects.length - 1} onClick={() => commit({ ...clip, effects: moveEditorEffect(clip.effects, effect.id, 1) })}><ChevronDown className="size-3" aria-hidden="true" /></Button>
                      <Button variant="ghost" size="xs" icon className="rounded-sm text-fail-text hover:not-disabled:bg-fail-surface" aria-label={t`删除效果 ${effectLabel(effect.kind)}`} disabled={readOnly} onClick={() => commit({ ...clip, effects: clip.effects.filter((candidate) => candidate.id !== effect.id) })}><Trash2 className="size-3" aria-hidden="true" /></Button>
                    </div>
                    {supportedKind === null ? <p className="mt-1 text-base text-fail-text"><Trans>该效果不受当前渲染器支持，请禁用或删除。</Trans></p> : null}
                    {schema.map((parameter) => (
                      <label key={parameter.key} className="mt-2 grid grid-cols-[minmax(0,1fr)_88px] items-center gap-2 text-xs">
                        <span>{effectParameterLabel(parameter.key)}</span>
                        <CommitInput
                          type="number"
                          min={parameter.minimum}
                          max={parameter.maximum}
                          step={parameter.step}
                          mono
                          ground="bg"
                          className="px-2"
                          aria-label={`${effectLabel(effect.kind)} ${effectParameterLabel(parameter.key)}`}
                          disabled={readOnly || !effect.enabled}
                          value={editorEffectParameter(effect, parameter)}
                          onCommit={commitNumber((value) => ({
                            ...clip,
                            effects: clip.effects.map((candidate) => candidate.id === effect.id
                              ? setEditorEffectParameter(candidate, parameter, value)
                              : candidate),
                          }))}
                        />
                      </label>
                    ))}
                  </li>
                </Surface>
              );
            })}
          </ol>
        </section>
      ) : null}
      {clip.text !== null ? null : ([
        { field: 'video_in', label: t`视频入场转场`, channel: 'video', edge: 'in' },
        { field: 'video_out', label: t`视频出场转场`, channel: 'video', edge: 'out' },
        { field: 'audio_in', label: t`音频入场转场`, channel: 'audio', edge: 'in' },
        { field: 'audio_out', label: t`音频出场转场`, channel: 'audio', edge: 'out' },
      ] as const)
        .filter((item) => track.kind !== 'audio' || item.channel === 'audio')
        .map((item) => {
          const transition = clip.transitions[item.field];
          const otherField = `${item.channel}_${item.edge === 'in' ? 'out' : 'in'}` as keyof TimelineClip['transitions'];
          const otherDuration = clip.transitions[otherField]?.duration_seconds ?? 0;
          const maximumDuration = Math.max(0, Math.min(5, clip.placement.duration - otherDuration - 1 / fps));
          const setTransitionKind = (kind: EditorTransitionKind | null) => commit({
            ...clip,
            transitions: {
              ...clip.transitions,
              [item.field]: kind === null ? null : {
                kind,
                duration_seconds: snapTimeToFrame(Math.min(maximumDuration, transition?.duration_seconds ?? 1), fps),
              },
            },
          });
          return (
            <section key={item.field} className="mt-3 border-t border-divider pt-3" aria-label={item.label}>
              <label className="flex flex-col gap-1 text-xs">
                {item.label}
                <NativeSelect
                  size="sm"
                  disabled={readOnly || maximumDuration < 0.05}
                  value={transition?.kind ?? ''}
                  onChange={(event) => setTransitionKind(event.currentTarget.value === '' ? null : event.currentTarget.value as EditorTransitionKind)}
                >
                  <option value=""><Trans>无</Trans></option>
                  {item.channel === 'audio' ? (
                    <>
                      <option value="constant_power"><Trans>恒定功率</Trans></option>
                      <option value="fade"><Trans>线性淡化</Trans></option>
                    </>
                  ) : (
                    <>
                      <option value="fade"><Trans>淡化</Trans></option>
                      <option value="dip"><Trans>黑场</Trans></option>
                      <option value="flash"><Trans>闪白</Trans></option>
                      <option value="zoom"><Trans>缩放</Trans></option>
                      <option value="wipe"><Trans>擦除</Trans></option>
                      <option value="slide"><Trans>滑动</Trans></option>
                      <option value="blur"><Trans>模糊</Trans></option>
                      <option value="glitch"><Trans>故障</Trans></option>
                      <option value="spin"><Trans>旋转</Trans></option>
                    </>
                  )}
                </NativeSelect>
              </label>
              {transition === null ? null : (
                <label className="mt-2 flex flex-col gap-1 text-xs">
                  <Trans>持续时间（秒）</Trans>
                  <CommitInput
                    type="number"
                    min={0.05}
                    max={maximumDuration}
                    step={1 / fps}
                    mono
                    ground="bg"
                    aria-label={`${item.label} ${t`持续时间`}`}
                    disabled={readOnly}
                    value={transition.duration_seconds}
                    onCommit={commitNumber((value) => ({
                      ...clip,
                      transitions: {
                        ...clip.transitions,
                        [item.field]: {
                          ...transition,
                          duration_seconds: snapTimeToFrame(Math.min(maximumDuration, Math.max(0.05, value)), fps),
                        },
                      },
                    }))}
                  />
                </label>
              )}
            </section>
          );
        })}
    </>
  );
}
