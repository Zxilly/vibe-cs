/*
 * pages/settings — 设置 · AI 与 Agent (§7's fourth section, artboard 「补齐 ·
 * Agent 会话历史与设置」).
 *
 * The fifth round renamed 「AI」 to 「AI 与 Agent」 and split it into three
 * blocks: 模型 / 会话 / 操作确认. All three are drawn here; what is *in* them is
 * only what the wire carries.
 *
 * ═══════════════════════════════════════════════════════════════════════════
 *  Two decisions this section had to make
 * ═══════════════════════════════════════════════════════════════════════════
 *
 * ── 「录制前始终由你确认」 is not a setting ───────────────────────────────
 *
 * §4.5.3 rule ① — 「录制只由一次显式确认启动」 — is a rule of the system, so the
 * artboard draws the switch **on and unreachable** and says why in its own line:
 * 「不可关闭：录制会启动游戏并写出文件，必须有一次人工确认」. It is rendered from
 * `RECORDING_CONFIRMATION_LOCKED_ON`. The recording route enforces the same
 * acknowledgement; `AgentWorkspaceSettings` has no field for it.
 *
 * ── When the retention policy is applied (§10.1 gap 2, decided here) ──────
 *
 * `applyAgentSessionRetention` has no scheduler, and phase 3e was asked to
 * decide whether the frontend should call it once at startup. **It should not,
 * and this panel does not.** Three reasons:
 *
 *   · A renderer is not a scheduler. A sweep that only runs when a window is
 *     open makes 「30 天」 mean 「30 天，如果你最近开过应用」, and a user who
 *     leaves the app closed for a month gets the opposite of what they set.
 *   · A startup sweep is an irreversible delete triggered by no user action,
 *     performed before the user can see — let alone correct — the policy that
 *     drives it. A mis-set 「不保留」 would empty the workspace on next launch
 *     with nothing on screen to stop it.
 *   · It is the same shape as §4.5.3 rule ①: work that destroys or produces
 *     things needs an explicit confirmation, not an effect on mount.
 *
 * So the sweep has exactly one trigger here — 「立即应用」, behind a destructive
 * `Dialog` that names the policy and reports how many conversations went. The
 * periodic sweep belongs to the backend runtime (it is the only party that runs
 * when no window does); that is filed as a blocker rather than approximated.
 *
 * ── The five switches that used to have nowhere to go ────────────────────
 *
 * 「自动带入当前选中的 Demo 与选手」 in 会话, and 「应用剪辑变更前先预览」 /
 * 「显示 Agent 读取了哪些证据」 / 「默认成片时长」 / 「点评语气」 in 操作确认
 * were all absent through phase 3e, because `AgentWorkspaceSettings` was
 * `{ session_retention, take_limit }` and a switch with nowhere to store its
 * answer lies the moment the panel is reopened.
 *
 * Phase 3g-be added the fields (§10.11), so they are drawn now. Each writes the
 * *whole* settings document — the route replaces it, so a partial write would
 * silently reset whatever it omitted.
 */

import type { MessageDescriptor } from '@lingui/core';
import { useLingui } from '@lingui/react';
import { msg, t } from '@lingui/core/macro';
import { Plural, Trans } from '@lingui/react/macro';
import { useState } from 'react';

import { useAppConfig, useTestLlm, useUpdateAppConfig } from '../../../data/config';
import { dataErrorMessage, toDataError } from '../../../data/errors';
import { useNativeShell, useNativeShellAction, useRevealPath } from '../../../data/nativeShell';
import {
  useAgentSessionStorage,
  useAgentWorkspaceSettings,
  useApplyAgentSessionRetention,
  useClearAgentSessions,
  useExportAgentSessions,
  useUpdateAgentWorkspaceSettings,
} from '../../../data/sessions';
import { Skeleton } from '../../../design/data';
import { Alert, toast } from '../../../design/feedback';
import { Seg } from '../../../design/primitives';
import type { AgentWorkspaceSettings, LlmConfig } from '../../../shared/desktop/dto';
import { ModelBlock } from './AiAgentModelBlock';
import {
  AiAgentConfirmDialogs,
  RetentionRow,
  StorageRow,
  VideoLengthRow,
  type PendingConfirmation,
  type SavedExportResult,
} from './AiAgentWorkspaceRows';
import { RECORDING_CONFIRMATION_LOCKED_ON } from './aiAgentModel';
import { SettingsBlock, SettingsRow, SettingsSwitch, useReportSettingsDirty } from './settingsShared';

const SHOT_VIEW_OPTIONS: readonly { readonly value: AgentWorkspaceSettings['default_camera_style']; readonly label: MessageDescriptor }[] = [
  { value: 'pov', label: msg`第一人称` },
  { value: 'tracking', label: msg`跟随` },
  { value: 'orbit', label: msg`环绕` },
  { value: 'dolly', label: msg`推轨` },
  { value: 'static', label: msg`固定` },
  { value: 'crane', label: msg`升降` },
  { value: 'flyby', label: msg`飞越` },
];

export function AiAgentSection() {
  // The vocabulary tables hold `MessageDescriptor`s so the words are looked up
  // at render rather than frozen at import — see `domain/agent/types.ts`.
  const { i18n } = useLingui();
  const config = useAppConfig();
  const updateConfig = useUpdateAppConfig();
  const testLlm = useTestLlm();
  const settings = useAgentWorkspaceSettings();
  const storage = useAgentSessionStorage();
  const nativeShell = useNativeShell();
  const shellAction = useNativeShellAction();
  const revealPath = useRevealPath();

  const updateSettings = useUpdateAgentWorkspaceSettings();
  const applyRetention = useApplyAgentSessionRetention();
  const exportSessions = useExportAgentSessions();
  const clearSessions = useClearAgentSessions();

  const [confirming, setConfirming] = useState<PendingConfirmation>(null);
  const [confirmError, setConfirmError] = useState<string | null>(null);
  const [writeError, setWriteError] = useState<string | null>(null);
  const [removed, setRemoved] = useState<number | null>(null);
  const [llmDraft, setLlmDraft] = useState<LlmConfig | null>(null);
  const [clearApiKey, setClearApiKey] = useState(false);
  const [modelSaved, setModelSaved] = useState(false);
  const [exportingFile, setExportingFile] = useState(false);
  const [exportResult, setExportResult] = useState<SavedExportResult | null>(null);
  const [exportError, setExportError] = useState<string | null>(null);

  const current = settings.data;
  const settingsError = toDataError(settings.error, t`请重试`)?.message ?? null;

  const llmDirty = config.data !== undefined && (
    clearApiKey
    || (llmDraft !== null && JSON.stringify(llmDraft) !== JSON.stringify(config.data.llm))
  );
  useReportSettingsDirty(llmDirty);

  const write = async (next: AgentWorkspaceSettings) => {
    setWriteError(null);
    try {
      await updateSettings.mutateAsync(next);
    } catch (cause) {
      setWriteError(dataErrorMessage(cause) ?? t`设置没有保存成功`);
    }
  };

  const runRetention = async () => {
    setConfirmError(null);
    setWriteError(null);
    try {
      const result = await applyRetention.mutateAsync();
      setRemoved(result.removed_sessions);
      setConfirming(null);
    } catch (cause) {
      setConfirmError(dataErrorMessage(cause) ?? t`保留策略没有应用成功`);
    }
  };

  const runClear = async () => {
    setConfirmError(null);
    setWriteError(null);
    try {
      const result = await clearSessions.mutateAsync();
      setRemoved(result.removed_sessions);
      setConfirming(null);
    } catch (cause) {
      setConfirmError(dataErrorMessage(cause) ?? t`清空没有成功`);
    }
  };

  const runExport = async () => {
    if (exportingFile || exportSessions.isPending) return;
    setExportError(null);
    setExportingFile(true);
    try {
      const exported = await exportSessions.mutateAsync();
      const bytes = new TextEncoder().encode(JSON.stringify(exported, null, 2));
      const savedPath = await nativeShell.saveBytes({
        title: t`导出对话记录`,
        defaultFileName: `agent-sessions-${new Date().toISOString().slice(0, 10)}.json`,
        filters: [{ name: 'JSON', extensions: ['json'] }],
        bytes,
      });
      if (savedPath !== null) {
        setExportResult({
          count: exported.sessions.length,
          at: exported.exported_at,
          path: savedPath,
        });
        toast.success(t`对话记录已导出`, { description: savedPath });
      }
    } catch (cause) {
      const message = dataErrorMessage(cause) ?? t`导出对话记录失败，请重试`;
      setExportError(message);
      toast.error(t`对话记录未能导出`, { description: message });
    } finally {
      setExportingFile(false);
    }
  };

  return (
    <div data-settings-section="ai" className="flex flex-col">
      {writeError === null ? null : (
        <Alert
          className="mb-4"
          variant="danger"
          action={{
            label: <Trans>知道了</Trans>,
            onAction: () => {
              setWriteError(null);
            },
          }}
        >
          {writeError}
        </Alert>
      )}

      {removed === null ? null : (
        <Alert
          className="mb-4"
          variant="success"
          action={{
            label: <Trans>知道了</Trans>,
            onAction: () => {
              setRemoved(null);
            },
          }}
        >
          <Plural value={removed} other="已删除 # 条对话" />
        </Alert>
      )}

      <ModelBlock
        draft={llmDraft ?? config.data?.llm ?? null}
        hasApiKey={config.data?.llm_has_api_key ?? null}
        clearApiKey={clearApiKey}
        dirty={llmDirty}
        saved={modelSaved && !llmDirty}
        loading={config.isPending}
        error={toDataError(config.error, t`请重试`)?.message ?? null}
        disabled={updateConfig.isPending || testLlm.isPending}
        disabledReason={updateConfig.isPending ? t`正在保存` : testLlm.isPending ? t`正在测试` : undefined}
        saving={updateConfig.isPending}
        testing={testLlm.isPending}
        testResult={testLlm.data === undefined ? null : `${testLlm.data.provider} · ${testLlm.data.model}`}
        testError={toDataError(testLlm.error, t`请检查模型设置后重试`)?.message ?? null}
        onChange={(draft) => {
          setModelSaved(false);
          setLlmDraft(draft);
          if (draft.api_key.trim() !== '') setClearApiKey(false);
          testLlm.reset();
        }}
        onToggleClearApiKey={() => {
          setModelSaved(false);
          setClearApiKey((flag) => {
            const next = !flag;
            if (next) {
              const base = llmDraft ?? config.data?.llm;
              if (base !== undefined) setLlmDraft({ ...base, api_key: '' });
            }
            return next;
          });
          testLlm.reset();
        }}
        onReset={() => {
          setLlmDraft(null);
          setClearApiKey(false);
          setModelSaved(false);
          testLlm.reset();
        }}
        onSave={() => {
          const currentConfig = config.data;
          const draft = llmDraft ?? currentConfig?.llm;
          if (currentConfig === undefined || draft === undefined) return;
          const clearing = clearApiKey && draft.api_key.trim() === '';
          void updateConfig.mutateAsync({ ...currentConfig, llm: draft, clear_llm_api_key: clearing })
            .then(() => {
              setLlmDraft(null);
              setClearApiKey(false);
              setModelSaved(true);
              testLlm.reset();
              toast.success(t`模型设置已保存`);
            })
            .catch((cause) => {
              setWriteError(dataErrorMessage(cause) ?? t`模型设置没有保存成功`);
            });
        }}
        onTest={() => {
          const draft = llmDraft ?? config.data?.llm;
          if (draft !== undefined) testLlm.mutate(draft);
        }}
        onResetTest={() => testLlm.reset()}
        onRetry={() => void config.refetch()}
      />

      <SettingsBlock
        id="conversations"
        title={<Trans>对话</Trans>}
      >
        {settingsError !== null ? (
          <Alert
            variant="danger"
            action={{ label: <Trans>重试</Trans>, onAction: () => void settings.refetch() }}
          >
            <Trans>读不到 Agent 的对话设置：{settingsError}</Trans>
          </Alert>
        ) : current === undefined ? (
          <div aria-busy="true" className="flex flex-col gap-2.5">
            <Skeleton />
            <Skeleton width="88%" />
            <Skeleton width="92%" />
          </div>
        ) : (
          <>
            <RetentionRow
              current={current}
              disabled={updateSettings.isPending}
              disabledReason={updateSettings.isPending ? t`正在保存` : undefined}
              applying={applyRetention.isPending}
              onChange={(retention) => void write({ ...current, session_retention: retention })}
              onApplyNow={() => {
                setConfirmError(null);
                setConfirming('retention');
              }}
            />
          </>
        )}

        <StorageRow
          bytes={storage.data?.conversation_bytes ?? null}
          sessionCount={storage.data?.session_count ?? null}
          loading={storage.isPending}
          error={toDataError(storage.error, t`请重试`)?.message ?? null}
          onRetry={() => void storage.refetch()}
          onExport={() => void runExport()}
          exportButtonProps={shellAction.buttonProps}
          onRevealExport={(path) => revealPath(path)}
          exportResult={exportResult}
          exportError={exportError}
          onDismissExportError={() => setExportError(null)}
          onClear={() => {
            setConfirmError(null);
            setConfirming('clear');
          }}
          busy={exportingFile || exportSessions.isPending || clearSessions.isPending}
        />
      </SettingsBlock>

      <SettingsBlock
        id="behavior"
        title={<Trans>操作确认</Trans>}
      >
        <SettingsSwitch
          label={<Trans>录制前始终由你确认</Trans>}
          hint={<Trans>录制会启动游戏并写入文件，此确认无法关闭。</Trans>}
          name="recording-confirmation"
          ariaLabel={t`录制前始终由你确认`}
          checked={RECORDING_CONFIRMATION_LOCKED_ON}
          locked
        />

        {current === undefined ? null : (
          <>
            <SettingsSwitch
              label={<Trans>显示 Agent 读取了哪些证据</Trans>}
              hint={<Trans>在工作进度里展开 Agent 每次读取的回合与事件。</Trans>}
              name="show-evidence-reads"
              ariaLabel={t`显示 Agent 读取了哪些证据`}
              checked={current.show_evidence_reads}
              disabled={updateSettings.isPending}
              {...(updateSettings.isPending ? { disabledReason: t`正在保存` } : {})}
              onChange={(next) => void write({ ...current, show_evidence_reads: next })}
            />

            <VideoLengthRow
              value={current.default_video_seconds}
              disabled={updateSettings.isPending}
              disabledReason={updateSettings.isPending ? t`正在保存` : undefined}
              onCommit={(seconds) => void write({ ...current, default_video_seconds: seconds })}
            />

            <SettingsRow
              label={<Trans>默认视角</Trans>}
              hint={<Trans>Agent 创建片段时默认使用这个视角。每个片段仍可单独调整。</Trans>}
              {...(updateSettings.isPending ? { disabledReason: t`正在保存` } : {})}
            >
              <Seg
                name="default-shot-view"
                size="sm"
                value={current.default_camera_style}
                aria-label={t`默认视角`}
                options={SHOT_VIEW_OPTIONS.map((view) => ({
                  value: view.value,
                  label: i18n._(view.label),
                  disabled: updateSettings.isPending,
                }))}
                onChange={(next) => void write({ ...current, default_camera_style: next })}
              />
            </SettingsRow>

            <SettingsRow
              label={<Trans>点评语气</Trans>}
              hint={<Trans>Agent 撰写点评和片段说明时使用的语气。</Trans>}
              {...(updateSettings.isPending ? { disabledReason: t`正在保存` } : {})}
            >
              <Seg
                name="commentary-tone"
                size="sm"
                value={current.commentary_tone}
                aria-label={t`点评语气`}
                options={[
                  {
                    value: 'professional' as const,
                    label: <Trans>专业</Trans>,
                    disabled: updateSettings.isPending,
                  },
                  {
                    value: 'broadcast' as const,
                    label: <Trans>节目化</Trans>,
                    disabled: updateSettings.isPending,
                  },
                ]}
                onChange={(tone) => void write({ ...current, commentary_tone: tone })}
              />
            </SettingsRow>
          </>
        )}
      </SettingsBlock>

      <AiAgentConfirmDialogs
        confirming={confirming}
        confirmError={confirmError}
        applyingRetention={applyRetention.isPending}
        clearingSessions={clearSessions.isPending}
        onClose={() => {
          setConfirming(null);
          setConfirmError(null);
        }}
        onDismissError={() => setConfirmError(null)}
        onConfirmRetention={() => void runRetention()}
        onConfirmClear={() => void runClear()}
      />
    </div>
  );
}
