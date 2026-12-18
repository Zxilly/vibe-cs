import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';

import { useMatchAnalysis } from '../../../data/match';
import { Checkbox, NativeSelect } from '../../../design/primitives';
import type { CaptureIntent, RecordingVoicePolicy, TimelineClip } from '../../../shared/desktop/dto';
import { CommitInput, type CommitResult } from '../CommitInput';
import {
  CAPTURE_CAMERA_FOV_RANGE,
  CAPTURE_VIEWMODEL_FOV_RANGE,
  captureTargetOptions,
  parseInspectorNumber,
  updateCaptureIntent,
  updateCapturePresentation,
} from './clipInspectorHelpers';

/**
 * POV target and the per-shot presentation of a Capture Intent. Each control
 * commits one Human Edit; the Program Monitor re-projects the live scene from
 * the new Project revision.
 */
export function ClipCaptureCameraFields({ clip, intent, readOnly, commit }: {
  readonly clip: TimelineClip;
  readonly intent: CaptureIntent;
  readonly readOnly: boolean;
  readonly commit: (next: TimelineClip) => CommitResult;
}) {
  const analysis = useMatchAnalysis(intent.demo_id);
  const targets = captureTargetOptions(intent.player_id, analysis.data?.players);
  const presentation = intent.presentation;
  const pov = intent.camera_style === 'pov';
  const commitRange = (range: { readonly min: number; readonly max: number }, apply: (value: number) => TimelineClip) =>
    (text: string): CommitResult => {
      const parsed = parseInspectorNumber(text);
      if (parsed === null) return t`请输入数字`;
      return commit(apply(Math.min(range.max, Math.max(range.min, parsed))));
    };
  return (
    <div data-capture-camera-fields className="mt-2 flex flex-col gap-2 text-xs">
      <label className="flex flex-col gap-1">
        <Trans>玩家</Trans>
        <NativeSelect
          size="sm"
          disabled={readOnly}
          value={intent.player_id}
          aria-label={t`玩家`}
          onChange={(event) => commit(updateCaptureIntent(clip, { player_id: event.currentTarget.value }))}
        >
          {targets.map((target) => (
            <option key={target.id} value={target.id}>
              {target.name === '' ? t`未知玩家` : target.name}
            </option>
          ))}
        </NativeSelect>
      </label>
      <Checkbox
        size="sm"
        disabled={readOnly}
        checked={presentation !== null}
        onChange={(custom) => commit(custom
          ? updateCapturePresentation(clip, {})
          : updateCaptureIntent(clip, { presentation: null }))}
      >
        <Trans>自定义</Trans>
      </Checkbox>
      {presentation === null ? null : (
        <div className="grid grid-cols-2 gap-2">
          {pov ? (
            <>
              <label className="flex min-w-0 flex-col gap-1">
                FOV
                <CommitInput type="number" min={CAPTURE_CAMERA_FOV_RANGE.min} max={CAPTURE_CAMERA_FOV_RANGE.max} step={1} mono ground="bg" className="px-2"
                  disabled={readOnly} value={presentation.camera_fov} aria-label="FOV"
                  onCommit={commitRange(CAPTURE_CAMERA_FOV_RANGE, (value) => updateCapturePresentation(clip, { camera_fov: value }))} />
              </label>
              <label className="flex min-w-0 flex-col gap-1">
                Viewmodel FOV
                <CommitInput type="number" min={CAPTURE_VIEWMODEL_FOV_RANGE.min} max={CAPTURE_VIEWMODEL_FOV_RANGE.max} step={1} mono ground="bg" className="px-2"
                  disabled={readOnly} value={presentation.viewmodel_fov} aria-label="Viewmodel FOV"
                  onCommit={commitRange(CAPTURE_VIEWMODEL_FOV_RANGE, (value) => updateCapturePresentation(clip, { viewmodel_fov: value }))} />
              </label>
            </>
          ) : null}
          <label className="flex min-w-0 flex-col gap-1">
            <Trans>闪光弹</Trans>
            <CommitInput type="number" min={0} max={255} step={1} mono ground="bg" className="px-2"
              disabled={readOnly} value={presentation.flash_alpha} aria-label={t`闪光弹`}
              onCommit={commitRange({ min: 0, max: 255 }, (value) => updateCapturePresentation(clip, { flash_alpha: Math.round(value) }))} />
          </label>
          <label className="flex min-w-0 flex-col gap-1">
            <Trans>语音</Trans>
            <NativeSelect
              size="sm"
              disabled={readOnly}
              value={presentation.voice}
              aria-label={t`语音`}
              onChange={(event) => commit(updateCapturePresentation(clip, { voice: event.currentTarget.value as RecordingVoicePolicy }))}
            >
              <option value="all_players"><Trans>全部保留</Trans></option>
              <option value="target_only"><Trans>只保留目标选手</Trans></option>
              <option value="muted"><Trans>全部静音</Trans></option>
            </NativeSelect>
          </label>
          <Checkbox size="sm" disabled={readOnly} checked={presentation.show_hud}
            onChange={(showHud) => commit(updateCapturePresentation(clip, { show_hud: showHud }))}>
            HUD
          </Checkbox>
          <Checkbox size="sm" disabled={readOnly} checked={presentation.show_radar}
            onChange={(showRadar) => commit(updateCapturePresentation(clip, { show_radar: showRadar }))}>
            <Trans>雷达</Trans>
          </Checkbox>
        </div>
      )}
    </div>
  );
}
