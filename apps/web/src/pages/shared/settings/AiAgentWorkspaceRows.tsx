import { t } from '@lingui/core/macro';
import { Plural, Trans } from '@lingui/react/macro';
import { useState } from 'react';

import { retentionOptionId } from '../../../data/sessions';
import { Skeleton } from '../../../design/data';
import { Alert, Dialog } from '../../../design/feedback';
import { Button, InputGroup, InputGroupInput, InputGroupText, Seg } from '../../../design/primitives';
import { formatBytes } from '../../../domain/media/outputModel';
import type { AgentSessionRetention, AgentWorkspaceSettings } from '../../../shared/desktop/dto';
import { retentionChoices, retentionFromOptionId } from './aiAgentModel';
import { SettingsRow, useReportSettingsDirty } from './settingsShared';

export type PendingConfirmation = 'retention' | 'clear' | null;

export interface SavedExportResult {
  readonly count: number;
  readonly at: string;
  readonly path: string;
}

export interface RetentionRowProps {
  readonly current: AgentWorkspaceSettings;
  readonly disabled: boolean;
  readonly disabledReason: string | undefined;
  readonly applying: boolean;
  readonly onChange: (retention: AgentSessionRetention) => void;
  readonly onApplyNow: () => void;
}

export function RetentionRow({
  current,
  disabled,
  disabledReason,
  applying,
  onChange,
  onApplyNow,
}: RetentionRowProps) {
  const choices = retentionChoices(current.session_retention);
  const keepAll = current.session_retention.mode === 'all';
  const applyDisabled = keepAll || disabled || applying;
  const applyDisabledReason = keepAll
    ? t`当前策略为全部保留。`
    : applying
      ? t`正在按保留策略清理`
      : disabledReason;

  return (
    <>
      <SettingsRow
        label={<Trans>保留多久</Trans>}
        hint={<Trans>设置对话记录的保留范围。</Trans>}
        {...(disabledReason === undefined ? {} : { disabledReason })}
      >
        <Seg
          name="agent-session-retention"
          size="sm"
          aria-label={t`对话保留多久`}
          value={retentionOptionId(current.session_retention)}
          options={choices.map((choice) => ({
            value: retentionOptionId(choice),
            label: <RetentionLabel retention={choice} />,
            disabled,
          }))}
          onChange={(id) => {
            const next = retentionFromOptionId(id, choices);
            if (next !== null) onChange(next);
          }}
        />
      </SettingsRow>
      {/* The sweep has no scheduler on the wire — see AiAgentSection's header for
          why the frontend does not invent one. This button is its one
          trigger, and it is a confirmation away from deleting. */}
      <SettingsRow
        label={<Trans>立即清理</Trans>}
        hint={<Trans>新策略作用于后续对话；点「立即应用」可按当前策略清理旧对话。</Trans>}
      >
        <Button
          size="sm"
          data-setting-action="apply-retention"
          disabled={applyDisabled}
          {...(applyDisabled && applyDisabledReason !== undefined ? { disabledReason: applyDisabledReason } : {})}
          onClick={onApplyNow}
        >
          <Trans>立即应用</Trans>
        </Button>
      </SettingsRow>
    </>
  );
}

function RetentionLabel({ retention }: { retention: AgentSessionRetention }) {
  switch (retention.mode) {
    case 'all':
      return <Trans>全部保留</Trans>;
    case 'recent_count':
      return <Plural value={retention.count} other="最近 # 条" />;
    case 'max_age_days':
      return <Plural value={retention.days} other="# 天" />;
    default:
      return <Trans>保留 0 条</Trans>;
  }
}

export interface VideoLengthRowProps {
  readonly value: number;
  readonly disabled: boolean;
  readonly disabledReason: string | undefined;
  readonly onCommit: (seconds: number) => void;
}

/** The service's own bounds for `default_video_seconds` (domain `validate`). */
const VIDEO_LENGTH_MIN = 5;
const VIDEO_LENGTH_MAX = 3600;

/**
 * 「默认成片时长」. This is a target, not a ceiling, and the hint says so: a
 * plan that needs 44 seconds is not truncated to fit it.
 *
 * A number field rather than a row of stops. The stored default is 180 and
 * the service accepts 5…3600, so any fixed set of stops leaves the value most
 * people actually have with no selected option — and one click away from a
 * value they cannot get back to. The draft is local until the field is left,
 * like every other text field here, and an out-of-range number keeps its
 * draft and says so instead of being silently clamped or dropped.
 */
export function VideoLengthRow({ value, disabled, disabledReason, onCommit }: VideoLengthRowProps) {
  const [draft, setDraft] = useState<string | null>(null);
  const shown = draft ?? String(value);
  const parsed = Number(shown);
  const invalid = draft !== null
    && (draft.trim() === '' || !Number.isInteger(parsed) || parsed < VIDEO_LENGTH_MIN || parsed > VIDEO_LENGTH_MAX);
  const invalidId = 'setting-default-video-seconds-invalid';
  useReportSettingsDirty(draft !== null && shown !== String(value));

  const commit = () => {
    if (invalid) return;
    setDraft(null);
    if (draft !== null && parsed !== value) onCommit(parsed);
  };

  return (
    <SettingsRow
      label={<Trans>默认成片时长</Trans>}
      hint={<Trans>作为剪辑目标时长参考。失焦或按 Enter 保存。</Trans>}
      {...(disabledReason === undefined ? {} : { disabledReason })}
    >
      <div className="flex w-40 flex-col gap-1">
        <InputGroup size="sm" invalid={invalid}>
          <InputGroupInput
            type="number"
            inputMode="numeric"
            min={VIDEO_LENGTH_MIN}
            max={VIDEO_LENGTH_MAX}
            step={1}
            value={shown}
            disabled={disabled}
            data-setting="default-video-seconds"
            aria-label={t`默认成片时长`}
            aria-invalid={invalid ? true : undefined}
            aria-describedby={invalid ? invalidId : undefined}
            onChange={(event) => setDraft(event.target.value)}
            onBlur={commit}
            onKeyDown={(event) => {
              if (event.key === 'Enter') {
                event.preventDefault();
                commit();
              } else if (event.key === 'Escape') {
                setDraft(null);
              }
            }}
          />
          <InputGroupText>
            <Trans>秒</Trans>
          </InputGroupText>
        </InputGroup>
        {invalid ? (
          <p id={invalidId} className="text-sm leading-normal text-fail-text">
            <Trans>
              只接受 {VIDEO_LENGTH_MIN} 到 {VIDEO_LENGTH_MAX} 之间的整数秒。
            </Trans>
          </p>
        ) : null}
      </div>
    </SettingsRow>
  );
}

export interface StorageRowProps {
  readonly bytes: number | null;
  readonly sessionCount: number | null;
  readonly loading: boolean;
  readonly error: string | null;
  readonly onRetry: () => void;
  readonly onExport: () => void;
  readonly exportButtonProps: { readonly disabled: boolean; readonly disabledReason?: string };
  readonly onRevealExport: (path: string) => void;
  readonly exportResult: SavedExportResult | null;
  readonly exportError: string | null;
  readonly onDismissExportError: () => void;
  readonly onClear: () => void;
  readonly busy: boolean;
}

/**
 * 「当前占用 38 MB · 14 条会话」 plus 导出 / 清空会话.
 *
 * `plan_bytes` is printed beside it because it is the honest half of a clear:
 * `AgentSessionStorageStats` splits the two on purpose, and the confirmation
 * dialog would otherwise be the only place the user learns that clearing
 * conversations frees none of the plan storage.
 */
export function StorageRow({
  bytes,
  sessionCount,
  loading,
  error,
  onRetry,
  onExport,
  exportButtonProps,
  onRevealExport,
  exportResult,
  exportError,
  onDismissExportError,
  onClear,
  busy,
}: StorageRowProps) {
  const conversation = formatBytes(bytes);
  const actionDisabled = busy || loading;
  const actionDisabledReason = loading
    ? t`正在读取对话占用`
    : busy
      ? t`正在处理上一次操作`
      : undefined;
  const exportDisabled = actionDisabled || exportButtonProps.disabled;
  const exportDisabledReason = exportButtonProps.disabled
    ? exportButtonProps.disabledReason
    : actionDisabledReason;
  const noSessions = sessionCount === 0;
  const clearDisabled = actionDisabled || noSessions;
  const clearDisabledReason = noSessions
    ? t`当前没有可清空的对话`
    : actionDisabledReason;

  return (
    <div className="flex flex-col gap-2.5 border-t border-divider pt-3">
      {error !== null ? (
        <Alert variant="danger" action={{ label: <Trans>重试</Trans>, onAction: onRetry }}>
          <Trans>读不到对话占用：{error}</Trans>
        </Alert>
      ) : null}

      {exportError === null ? null : (
        <Alert
          variant="danger"
          onDismiss={onDismissExportError}
          action={{ label: <Trans>重试</Trans>, onAction: onExport }}
        >
          <Trans>导出没有完成：{exportError}</Trans>
        </Alert>
      )}

      {exportResult === null ? null : (
        <div data-export-result="" className="flex flex-wrap items-center gap-2 text-sm leading-normal text-neutral-700">
          <span className="min-w-0 break-all tabular-nums">
            <Plural value={exportResult.count} other="已导出 # 条对话" />
            {' · '}
            <code className="font-mono text-xs">{exportResult.path}</code>
            {' · '}
            <time dateTime={exportResult.at}>{exportResult.at}</time>
          </span>
          <Button
            size="sm"
            variant="ghost"
            {...exportButtonProps}
            onClick={() => onRevealExport(exportResult.path)}
          >
            <Trans>定位文件</Trans>
          </Button>
        </div>
      )}

      <div className="flex flex-wrap items-center gap-2.5">
        <div className="min-w-0 flex-1 text-sm text-neutral-800">
          {loading ? (
            <div aria-busy="true" className="flex flex-col gap-2">
              <Skeleton width="56%" className="h-3.5" />
              <Skeleton width="40%" />
            </div>
          ) : (
            <>
              <p className="font-medium tabular-nums text-text">
                {/* Every fact here is omitted when the stat is absent — never a
                    「0 B」 standing in for 「不知道」. */}
                {conversation === null ? null : <Trans>当前占用 {conversation}</Trans>}
                {conversation !== null && sessionCount !== null ? ' · ' : null}
                {sessionCount === null ? null : (
                  <Plural value={sessionCount} other="# 条对话" />
                )}
              </p>
              <p className="mt-1 text-sm text-neutral-600">
                <Trans>保存在本机。</Trans>
              </p>
            </>
          )}
        </div>

        <Button
          size="sm"
          data-setting-action="export"
          onClick={onExport}
          {...(exportDisabled
            ? { disabled: true, ...(exportDisabledReason === undefined ? {} : { disabledReason: exportDisabledReason }) }
            : { disabled: false })}
        >
          <Trans>导出</Trans>
        </Button>
        <Button
          size="sm"
          data-setting-action="clear"
          onClick={onClear}
          {...(clearDisabled
            ? { disabled: true, ...(clearDisabledReason === undefined ? {} : { disabledReason: clearDisabledReason }) }
            : { disabled: false })}
        >
          <Trans>清空对话</Trans>
        </Button>
      </div>
    </div>
  );
}

export interface AiAgentConfirmDialogsProps {
  readonly confirming: PendingConfirmation;
  readonly confirmError: string | null;
  readonly applyingRetention: boolean;
  readonly clearingSessions: boolean;
  readonly onClose: () => void;
  readonly onDismissError: () => void;
  readonly onConfirmRetention: () => void;
  readonly onConfirmClear: () => void;
}

export function AiAgentConfirmDialogs({
  confirming,
  confirmError,
  applyingRetention,
  clearingSessions,
  onClose,
  onDismissError,
  onConfirmRetention,
  onConfirmClear,
}: AiAgentConfirmDialogsProps) {
  return (
    <>
      <Dialog
        open={confirming === 'retention'}
        tone="destructive"
        title={<Trans>现在按保留策略清理对话？</Trans>}
        confirmLabel={<Trans>立即应用</Trans>}
        busy={applyingRetention}
        onClose={onClose}
        onConfirm={onConfirmRetention}
      >
        <div className="flex flex-col gap-3">
          <p>
            <Trans>
              将按保留策略删除超出范围的对话。
            </Trans>
          </p>
          {confirmError === null ? null : (
            <Alert variant="danger" onDismiss={onDismissError}>
              {confirmError}
            </Alert>
          )}
        </div>
      </Dialog>

      <Dialog
        open={confirming === 'clear'}
        tone="destructive"
        title={<Trans>清空全部对话？</Trans>}
        confirmLabel={<Trans>清空对话</Trans>}
        busy={clearingSessions}
        onClose={onClose}
        onConfirm={onConfirmClear}
      >
        <div className="flex flex-col gap-3">
          <p>
            <Trans>
              将删除全部对话记录。
            </Trans>
          </p>
          {confirmError === null ? null : (
            <Alert variant="danger" onDismiss={onDismissError}>
              {confirmError}
            </Alert>
          )}
        </div>
      </Dialog>
    </>
  );
}
