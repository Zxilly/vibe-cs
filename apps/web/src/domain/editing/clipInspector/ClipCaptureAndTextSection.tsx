import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import type { ReactNode } from 'react';

import { toast } from '../../../design/feedback';
import { Button, Checkbox, NativeSelect } from '../../../design/primitives';
import {
  DEFAULT_EDITOR_TEXT_BACKGROUND,
  DEFAULT_EDITOR_TEXT_COLOR,
} from '../../../design/timeline';
import type { TimelineClip } from '../../../shared/desktop/dto';
import { CommitColorInput, CommitInput, type CommitResult } from '../CommitInput';
import { CameraFields, useCameraEditor } from '../CameraEditor';
import { ClipCaptureCameraFields } from './ClipCaptureCameraFields';
import {
  htmlColorInputValue,
  parseInspectorNumber,
  updateCaptureIntent,
} from './clipInspectorHelpers';

function CaptureIntentNumberField({
  label,
  value,
  step,
  readOnly,
  onCommit,
}: {
  readonly label: string;
  readonly value: number;
  readonly step: number;
  readonly readOnly: boolean;
  readonly onCommit: (text: string) => CommitResult;
}) {
  return (
    <label className="flex min-w-0 flex-col gap-1 text-xs">
      {label}
      <CommitInput
        type="number"
        min={0}
        step={step}
        mono
        ground="bg"
        className="px-2"
        disabled={readOnly}
        value={value}
        aria-label={label}
        onCommit={onCommit}
      />
    </label>
  );
}

const COMMON_FONT_FAMILIES = [
  'Noto Sans SC',
  'Microsoft YaHei',
  'SimHei',
  'Arial',
  'Impact',
  'Georgia',
  'Roboto Mono',
] as const;

export function ClipCaptureAndTextSection({
  clip,
  simpleMode = false,
  readOnly,
  readOnlyReason,
  cameraPreview,
  commit,
  commitNumber,
}: {
  readonly clip: TimelineClip;
  readonly simpleMode?: boolean | undefined;
  readonly readOnly: boolean;
  readonly readOnlyReason: string | undefined;
  readonly cameraPreview: ReactNode;
  readonly commit: (next: TimelineClip) => CommitResult;
  readonly commitNumber: (apply: (value: number) => TimelineClip) => (text: string) => CommitResult;
}) {
  const editor = useCameraEditor(clip.id);
  const textStyle = clip.text;
  return (
    <>
      {clip.capture_intent === null ? null : (
        <section aria-label={t`镜头与运镜`}>
          <label className="mt-2 flex flex-col gap-1 text-xs">
            <Trans>运镜方式</Trans>
            <NativeSelect
              size="sm"
              disabled={readOnly}
              value={clip.capture_intent.camera_style}
              aria-label={t`运镜方式`}
              onChange={(event) => event.currentTarget.value === 'free' ? editor?.activate() : commit(updateCaptureIntent(clip, {
                camera_style: event.currentTarget.value as NonNullable<TimelineClip['capture_intent']>['camera_style'],
              }))}
            >
              <option value="free" disabled={!(editor?.canActivate ?? false)}><Trans>自由摄像机</Trans></option>
              <option value="pov"><Trans>第一人称</Trans></option>
              <option value="static"><Trans>固定机位</Trans></option>
              <option value="tracking"><Trans>跟随</Trans></option>
              <option value="dolly"><Trans>推轨</Trans></option>
              <option value="orbit"><Trans>环绕</Trans></option>
              <option value="crane"><Trans>升降</Trans></option>
              <option value="flyby"><Trans>掠过</Trans></option>
            </NativeSelect>
          </label>
          {clip.capture_intent.camera_style !== 'free' && editor?.freeDisabledReason !== undefined && (
            <div className="mt-1 flex items-center justify-between gap-2 text-xs text-neutral-500" data-free-camera-hint="">
              <span>{editor.freeDisabledReason}</span>
              {!editor.playheadInsideClip && (
                <Button size="xs" variant="secondary" onClick={editor.seekToClip}>
                  <Trans>定位到片段</Trans>
                </Button>
              )}
            </div>
          )}
          {clip.capture_intent.camera_style === 'free' && <CameraFields editor={editor} />}
          {simpleMode ? (
            <details className="mt-2 border-t border-divider pt-2">
              <summary className="cursor-pointer select-none text-xs font-medium text-neutral-600 hover:text-text">
                <Trans>展开高级录制与视角参数</Trans>
              </summary>
              <ClipCaptureCameraFields clip={clip} intent={clip.capture_intent} readOnly={readOnly} commit={commit} />
              <div className="mt-2 grid grid-cols-2 gap-2">
                <CaptureIntentNumberField
                  label={t`开始 tick`}
                  value={clip.capture_intent.start_tick}
                  step={1}
                  readOnly={readOnly}
                  onCommit={(text) => {
                    const parsed = parseInspectorNumber(text);
                    if (parsed === null) return t`请输入数字`;
                    const nextStart = Math.max(0, Math.trunc(parsed));
                    if (clip.capture_intent !== null && nextStart >= clip.capture_intent.end_tick) {
                      return t`开始 tick 须小于结束 tick`;
                    }
                    return commit(updateCaptureIntent(clip, { start_tick: nextStart }));
                  }}
                />
                <CaptureIntentNumberField
                  label={t`结束 tick`}
                  value={clip.capture_intent.end_tick}
                  step={1}
                  readOnly={readOnly}
                  onCommit={(text) => {
                    const parsed = parseInspectorNumber(text);
                    if (parsed === null) return t`请输入数字`;
                    const nextEnd = Math.max(0, Math.trunc(parsed));
                    if (clip.capture_intent !== null && nextEnd <= clip.capture_intent.start_tick) {
                      return t`结束 tick 须大于开始 tick`;
                    }
                    return commit(updateCaptureIntent(clip, { end_tick: nextEnd }));
                  }}
                />
                <CaptureIntentNumberField label={t`前留白（秒）`} value={clip.capture_intent.pre_roll_seconds} step={0.1} readOnly={readOnly} onCommit={commitNumber((value) => updateCaptureIntent(clip, { pre_roll_seconds: Math.max(0, value) }))} />
                <CaptureIntentNumberField label={t`后留白（秒）`} value={clip.capture_intent.post_roll_seconds} step={0.1} readOnly={readOnly} onCommit={commitNumber((value) => updateCaptureIntent(clip, { post_roll_seconds: Math.max(0, value) }))} />
              </div>
              {cameraPreview}
            </details>
          ) : (
            <>
              <ClipCaptureCameraFields clip={clip} intent={clip.capture_intent} readOnly={readOnly} commit={commit} />
              <div className="mt-2 grid grid-cols-2 gap-2">
                <CaptureIntentNumberField
                  label={t`开始 tick`}
                  value={clip.capture_intent.start_tick}
                  step={1}
                  readOnly={readOnly}
                  onCommit={(text) => {
                    const parsed = parseInspectorNumber(text);
                    if (parsed === null) return t`请输入数字`;
                    const nextStart = Math.max(0, Math.trunc(parsed));
                    if (clip.capture_intent !== null && nextStart >= clip.capture_intent.end_tick) {
                      return t`开始 tick 须小于结束 tick`;
                    }
                    return commit(updateCaptureIntent(clip, { start_tick: nextStart }));
                  }}
                />
                <CaptureIntentNumberField
                  label={t`结束 tick`}
                  value={clip.capture_intent.end_tick}
                  step={1}
                  readOnly={readOnly}
                  onCommit={(text) => {
                    const parsed = parseInspectorNumber(text);
                    if (parsed === null) return t`请输入数字`;
                    const nextEnd = Math.max(0, Math.trunc(parsed));
                    if (clip.capture_intent !== null && nextEnd <= clip.capture_intent.start_tick) {
                      return t`结束 tick 须大于开始 tick`;
                    }
                    return commit(updateCaptureIntent(clip, { end_tick: nextEnd }));
                  }}
                />
                <CaptureIntentNumberField label={t`前留白（秒）`} value={clip.capture_intent.pre_roll_seconds} step={0.1} readOnly={readOnly} onCommit={commitNumber((value) => updateCaptureIntent(clip, { pre_roll_seconds: Math.max(0, value) }))} />
                <CaptureIntentNumberField label={t`后留白（秒）`} value={clip.capture_intent.post_roll_seconds} step={0.1} readOnly={readOnly} onCommit={commitNumber((value) => updateCaptureIntent(clip, { post_roll_seconds: Math.max(0, value) }))} />
              </div>
              {cameraPreview}
            </>
          )}
          {clip.material.kind === 'planned' ? null : (
            <Button
              className="mt-2 w-full"
              block
              size="sm"
              variant="secondary"
              disabled={readOnly}
              disabledReason={readOnlyReason}
              onClick={() => {
                const updated = commit({ ...clip, material: { kind: 'planned' } });
                if (updated === true) {
                  toast.info(t`已标记「${clip.name}」为待重录`, {
                    description: t`原文件会保留，导出时将重新采集此镜头。`,
                  });
                }
              }}
            >
              <Trans>下次导出时重新录制</Trans>
            </Button>
          )}
        </section>
      )}
      {textStyle === null ? null : (
        <section aria-label={t`文字样式`}>
          <label className="mt-2 flex flex-col gap-1 text-xs">
            <Trans>文字内容</Trans>
            <CommitInput
              multiline
              maxLength={1_000}
              aria-label={t`文字内容`}
              disabled={readOnly}
              value={textStyle.content}
              onCommit={(text) => commit({ ...clip, text: { ...textStyle, content: text } })}
            />
          </label>
          <div className="mt-2 grid grid-cols-2 gap-2">
            <label className="flex flex-col gap-1 text-xs">
              <Trans>字体</Trans>
              {simpleMode ? (
                <NativeSelect
                  size="sm"
                  aria-label={t`字体`}
                  disabled={readOnly}
                  value={textStyle.font_family}
                  onChange={(event) => commit({ ...clip, text: { ...textStyle, font_family: event.currentTarget.value } })}
                >
                  {!COMMON_FONT_FAMILIES.includes(textStyle.font_family as (typeof COMMON_FONT_FAMILIES)[number]) ? (
                    <option value={textStyle.font_family}>{textStyle.font_family}</option>
                  ) : null}
                  {COMMON_FONT_FAMILIES.map((family) => (
                    <option key={family} value={family}>{family}</option>
                  ))}
                </NativeSelect>
              ) : (
                <CommitInput
                  ground="bg"
                  aria-label={t`字体`}
                  disabled={readOnly}
                  value={textStyle.font_family}
                  onCommit={(text) => text.trim() === '' ? t`字体不能为空` : commit({ ...clip, text: { ...textStyle, font_family: text.trim() } })}
                />
              )}
            </label>
            <label className="flex flex-col gap-1 text-xs">
              <Trans>字号</Trans>
              <CommitInput
                type="number"
                min={6}
                max={512}
                step={1}
                mono
                ground="bg"
                aria-label={t`字号`}
                disabled={readOnly}
                value={textStyle.font_size}
                onCommit={commitNumber((value) => ({ ...clip, text: { ...textStyle, font_size: Math.min(512, Math.max(6, value)) } }))}
              />
            </label>
            <label className="flex items-center gap-2 text-xs">
              <Trans>文字颜色</Trans>
              <CommitColorInput
                label={t`文字颜色`}
                disabled={readOnly}
                value={htmlColorInputValue(textStyle.color, DEFAULT_EDITOR_TEXT_COLOR)}
                onCommit={(color) => commit({ ...clip, text: { ...textStyle, color } })}
              />
            </label>
            <label className="flex flex-col gap-1 text-xs">
              <Trans>对齐</Trans>
              <NativeSelect
                size="sm"
                disabled={readOnly}
                value={textStyle.align}
                onChange={(event) => commit({ ...clip, text: { ...textStyle, align: event.currentTarget.value } })}
              >
                <option value="left"><Trans>左对齐</Trans></option>
                <option value="center"><Trans>居中</Trans></option>
                <option value="right"><Trans>右对齐</Trans></option>
              </NativeSelect>
            </label>
          </div>
          <Checkbox
            size="sm"
            className="mt-2 text-xs"
            disabled={readOnly}
            checked={textStyle.background !== null}
            onChange={(enabled) => commit({
              ...clip,
              text: { ...textStyle, background: enabled ? DEFAULT_EDITOR_TEXT_BACKGROUND : null },
            })}
          >
            <Trans>启用文字背景</Trans>
          </Checkbox>
          {textStyle.background === null ? null : (
            <label className="mt-2 flex items-center gap-2 text-xs">
              <Trans>背景颜色</Trans>
              <CommitColorInput
                label={t`背景颜色`}
                disabled={readOnly}
                value={htmlColorInputValue(textStyle.background, DEFAULT_EDITOR_TEXT_BACKGROUND)}
                onCommit={(background) => commit({ ...clip, text: { ...textStyle, background } })}
              />
            </label>
          )}
        </section>
      )}
    </>
  );
}
