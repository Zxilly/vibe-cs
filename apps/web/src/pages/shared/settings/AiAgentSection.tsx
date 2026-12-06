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
import { ChevronRight } from 'lucide-react';
import { useState, type ReactNode } from 'react';

import { useAppConfig, useTestLlm, useUpdateAppConfig } from '../../../data/config';
import { dataErrorMessage, toDataError } from '../../../data/errors';
import { useNativeShell, useNativeShellAction, useRevealPath } from '../../../data/nativeShell';
import {
  retentionOptionId,
  useAgentSessionStorage,
  useAgentWorkspaceSettings,
  useApplyAgentSessionRetention,
  useClearAgentSessions,
  useExportAgentSessions,
  useUpdateAgentWorkspaceSettings,
} from '../../../data/sessions';
import { Skeleton } from '../../../design/data';
import { Dialog, Alert, toast } from '../../../design/feedback';
import {
  Button,
  Field,
  Input,
  InputGroup,
  InputGroupInput,
  InputGroupText,
  Seg,
  Textarea,
} from '../../../design/primitives';
import type {
  AgentSessionRetention,
  AgentWorkspaceSettings,
  JsonValue,
  LlmConfig,
  LlmParameterStyle,
} from '../../../shared/desktop/dto';
import { formatBytes } from '../../../domain/media/outputModel';
import {
  RECORDING_CONFIRMATION_LOCKED_ON,
  retentionChoices,
  retentionFromOptionId,
} from './aiAgentModel';
import { SettingsBlock, SettingsRow, SettingsSwitch, useReportSettingsDirty } from './settingsShared';

/** Which irreversible action is waiting for its second confirmation. */
type PendingConfirmation = 'retention' | 'clear' | null;

const SHOT_VIEW_OPTIONS: readonly { readonly value: AgentWorkspaceSettings['default_camera_style']; readonly label: MessageDescriptor }[] = [
  { value: 'pov', label: msg`第一人称` },
  { value: 'tracking', label: msg`跟随` },
  { value: 'orbit', label: msg`环绕` },
  { value: 'dolly', label: msg`推轨` },
  { value: 'static', label: msg`固定` },
  { value: 'crane', label: msg`升降` },
  { value: 'flyby', label: msg`飞越` },
];

interface SavedExportResult {
  readonly count: number;
  readonly at: string;
  readonly path: string;
}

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
          <Plural value={removed} other="已删除 # 条对话，作品、后台任务和成片都还在" />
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

      <Dialog
        open={confirming === 'retention'}
        tone="destructive"
        title={<Trans>现在按保留策略清理对话？</Trans>}
        confirmLabel={<Trans>立即应用</Trans>}
        busy={applyRetention.isPending}
        onClose={() => {
          setConfirming(null);
          setConfirmError(null);
        }}
        onConfirm={() => void runRetention()}
      >
        <div className="flex flex-col gap-3">
          <p>
            <Trans>
              超出保留范围的对话会被删除。作品、录制任务和成片不受影响。
            </Trans>
          </p>
          {confirmError === null ? null : (
            <Alert variant="danger" onDismiss={() => setConfirmError(null)}>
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
        busy={clearSessions.isPending}
        onClose={() => {
          setConfirming(null);
          setConfirmError(null);
        }}
        onConfirm={() => void runClear()}
      >
        <div className="flex flex-col gap-3">
          <p>
            <Trans>
              清空会删除全部对话记录。作品、录制任务和成片继续保留。
            </Trans>
          </p>
          {confirmError === null ? null : (
            <Alert variant="danger" onDismiss={() => setConfirmError(null)}>
              {confirmError}
            </Alert>
          )}
        </div>
      </Dialog>
    </div>
  );
}

/* ── the three blocks ────────────────────────────────────────────────────── */

interface ModelBlockProps {
  readonly draft: LlmConfig | null;
  readonly hasApiKey: boolean | null;
  readonly clearApiKey: boolean;
  readonly dirty: boolean;
  readonly saved: boolean;
  readonly loading: boolean;
  readonly error: string | null;
  readonly disabled: boolean;
  readonly disabledReason: string | undefined;
  readonly saving: boolean;
  readonly testing: boolean;
  readonly testResult: string | null;
  readonly testError: string | null;
  readonly onChange: (draft: LlmConfig) => void;
  readonly onToggleClearApiKey: () => void;
  readonly onReset: () => void;
  readonly onSave: () => void;
  readonly onTest: () => void;
  readonly onResetTest: () => void;
  readonly onRetry: () => void;
}

type ModelFieldName = 'provider' | 'model' | 'base_url' | 'api_key';

function ModelBlock({
  draft,
  hasApiKey,
  clearApiKey,
  dirty,
  saved,
  loading,
  error,
  disabled,
  disabledReason,
  saving,
  testing,
  testResult,
  testError,
  onChange,
  onToggleClearApiKey,
  onReset,
  onSave,
  onTest,
  onResetTest,
  onRetry,
}: ModelBlockProps) {
  const [parameterJsonDraft, setParameterJsonDraft] = useState<string | null>(null);
  const [parameterJsonError, setParameterJsonError] = useState<string | null>(null);
  const [touched, setTouched] = useState<ReadonlySet<ModelFieldName>>(new Set());
  const markTouched = (field: ModelFieldName) => {
    setTouched((prev) => (prev.has(field) ? prev : new Set([...prev, field])));
  };
  const parameters = providerParameterObject(draft?.parameters);
  const parametersAreObject = draft === null || parameters !== null;

  const providerError = draft !== null && draft.provider.trim() === '' ? t`请填写模型提供方` : null;
  const modelError = draft !== null && draft.model.trim() === '' ? t`请填写模型名称` : null;
  const baseUrlError = draft !== null && !/^https?:\/\//u.test(draft.base_url.trim())
    ? t`请输入以 http:// 或 https:// 开头的 API 地址`
    : null;
  const apiKeyRequired = hasApiKey === false && !clearApiKey;
  const apiKeyError = draft !== null && apiKeyRequired && draft.api_key.trim() === ''
    ? t`首次配置需要填写 API 密钥`
    : null;

  const saveInvalid = draft === null
    || providerError !== null
    || modelError !== null
    || baseUrlError !== null
    || apiKeyError !== null
    || !parametersAreObject
    || parameterJsonError !== null;
  const testInvalid = saveInvalid || (clearApiKey && draft.api_key.trim() === '');

  const showError = (field: ModelFieldName, err: string | null): string | null =>
    err !== null && (touched.has(field) || dirty) ? err : null;

  const saveDisabled = disabled || saveInvalid || !dirty;
  const saveDisabledReason = parameterJsonError
    ?? (!parametersAreObject ? t`请求参数必须是 JSON 对象` : null)
    ?? (saveInvalid ? t`请补齐上方标注的模型配置字段` : !dirty ? t`没有未保存的更改` : disabledReason);
  const testDisabled = disabled || testInvalid;
  const testDisabledReason = parameterJsonError
    ?? (!parametersAreObject ? t`请求参数必须是 JSON 对象` : null)
    ?? (clearApiKey && draft?.api_key.trim() === ''
      ? t`已标记清除密钥，无法测试连接`
      : testInvalid
        ? t`请补齐提供方、模型、API 地址和密钥`
        : disabledReason);

  return (
    <SettingsBlock
      id="model"
      title={<Trans>模型</Trans>}
      actions={draft === null ? undefined : (
        <>
          {dirty ? (
            <Button
              variant="ghost"
              size="sm"
              disabled={disabled}
              onClick={() => {
                setParameterJsonDraft(null);
                setParameterJsonError(null);
                setTouched(new Set());
                onReset();
              }}
            >
              <Trans>还原</Trans>
            </Button>
          ) : null}
          <Button
            variant="primary"
            size="sm"
            onClick={onSave}
            disabled={saveDisabled}
            {...(saveDisabled && saveDisabledReason !== undefined ? { disabledReason: saveDisabledReason } : {})}
          >
            {saving ? <Trans>正在保存</Trans> : <Trans>保存模型设置</Trans>}
          </Button>
          <Button
            size="sm"
            onClick={onTest}
            disabled={testDisabled}
            {...(testDisabled && testDisabledReason !== undefined ? { disabledReason: testDisabledReason } : {})}
          >
            {testing ? <Trans>正在测试</Trans> : <Trans>测试连接</Trans>}
          </Button>
        </>
      )}
    >
      {error !== null ? (
        <Alert variant="danger" action={{ label: <Trans>重试</Trans>, onAction: onRetry }}>
          <Trans>读不到模型配置：{error}</Trans>
        </Alert>
      ) : loading ? (
        <div aria-busy="true" data-model-skeleton="" className="flex flex-col gap-3">
          <div className="border-b border-divider pb-2">
            <Skeleton width="5rem" className="h-4" />
          </div>
          <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
            {MODEL_SKELETON_LABELS.map((labelWidth, index) => (
              // oxlint-disable-next-line react/no-array-index-key -- a static, never-reordered list; the position is the identity
              <div key={index} className="flex flex-col gap-1.5">
                <Skeleton width={labelWidth} className="h-3.5" />
                <Skeleton width="100%" className="h-[var(--h-ctl-md)] rounded-md" />
              </div>
            ))}
          </div>
          <Skeleton width="100%" className="h-[var(--h-row)] rounded-md" />
          <div className="flex flex-col gap-1.5">
            <Skeleton width="5.5rem" className="h-3.5" />
            <Skeleton width="100%" className="h-16 rounded-md" />
          </div>
        </div>
      ) : draft === null ? null : (
        <div className="flex flex-col gap-3">
          <p className="border-b border-divider pb-2 font-heading text-base">
            <Trans>连接信息</Trans>
          </p>
          <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
            {(() => {
              const err = showError('provider', providerError);
              return (
                <Field label={<Trans>提供方</Trans>} required {...(err === null ? {} : { error: err })}>
                  {(control) => (
                    <Input {...control} value={draft.provider} disabled={disabled} invalid={err !== null}
                      placeholder="openai-compatible"
                      onChange={(event) => onChange({ ...draft, provider: event.target.value })}
                      onBlur={() => markTouched('provider')} />
                  )}
                </Field>
              );
            })()}
            {(() => {
              const err = showError('model', modelError);
              return (
                <Field label={<Trans>模型</Trans>} required {...(err === null ? {} : { error: err })}>
                  {(control) => (
                    <Input {...control} value={draft.model} disabled={disabled} invalid={err !== null}
                      placeholder="gpt-4.1-mini"
                      onChange={(event) => onChange({ ...draft, model: event.target.value })}
                      onBlur={() => markTouched('model')} />
                  )}
                </Field>
              );
            })()}
            {(() => {
              const err = showError('base_url', baseUrlError);
              return (
                <Field
                  label={<Trans>API 地址</Trans>}
                  required
                  hint={<Trans>OpenAI 兼容接口，填写到 /v1。</Trans>}
                  {...(err === null ? {} : { error: err })}
                >
                  {(control) => (
                    <Input {...control} type="url" value={draft.base_url} disabled={disabled} invalid={err !== null}
                      placeholder="https://api.openai.com/v1"
                      onChange={(event) => onChange({ ...draft, base_url: event.target.value })}
                      onBlur={() => markTouched('base_url')} />
                  )}
                </Field>
              );
            })()}
            {(() => {
              const err = showError('api_key', apiKeyError);
              return (
                <Field
                  label={<Trans>API 密钥</Trans>}
                  hint={clearApiKey
                    ? <Trans>保存后将清除已保存的 API 密钥。</Trans>
                    : hasApiKey
                      ? <Trans>留空会保留已经安全保存的密钥。</Trans>
                      : <Trans>首次配置需要填写密钥。</Trans>}
                  {...(err === null ? {} : { error: err })}
                >
                  {(control) => (
                    <div className="flex items-center gap-2">
                      <Input {...control} type="password" value={draft.api_key} disabled={disabled} invalid={err !== null}
                        placeholder={clearApiKey ? t`保存后清除密钥` : hasApiKey ? '••••••••' : 'sk-…'}
                        onChange={(event) => onChange({ ...draft, api_key: event.target.value })}
                        onBlur={() => markTouched('api_key')} />
                      {hasApiKey ? (
                        <Button
                          size="sm"
                          variant={clearApiKey ? 'secondary' : 'ghost'}
                          disabled={disabled}
                          className="flex-none"
                          onClick={onToggleClearApiKey}
                        >
                          {clearApiKey ? <Trans>取消清除</Trans> : <Trans>清除密钥</Trans>}
                        </Button>
                      ) : null}
                    </div>
                  )}
                </Field>
              );
            })()}
          </div>
          <ProviderParametersEditor
            style={draft.parameter_style}
            parameters={parameters ?? {}}
            rawDraft={parameterJsonDraft}
            rawError={parameterJsonError}
            disabled={disabled}
            onStyleChange={(parameterStyle) => {
              setParameterJsonDraft(null);
              setParameterJsonError(null);
              onChange({ ...draft, parameter_style: parameterStyle });
            }}
            onParametersChange={(next) => {
              setParameterJsonDraft(null);
              setParameterJsonError(null);
              onChange({ ...draft, parameters: next });
            }}
            onRawChange={(raw) => {
              onResetTest();
              setParameterJsonDraft(raw);
              try {
                const parsed = JSON.parse(raw) as JsonValue;
                const object = providerParameterObject(parsed);
                const validation = validateProviderParameterObject(object);
                if (validation !== null) {
                  setParameterJsonError(validation);
                  return;
                }
                setParameterJsonError(null);
                onChange({ ...draft, parameters: object ?? {} });
              } catch {
                setParameterJsonError(t`请输入有效的 JSON 对象`);
              }
            }}
          />
          <Field
            label={<Trans>自定义指令</Trans>}
            hint={<Trans>留空使用默认指令。</Trans>}
          >
            {(control) => (
              <Textarea {...control} rows={2} value={draft.prompt} disabled={disabled}
                onChange={(event) => onChange({ ...draft, prompt: event.target.value })} />
            )}
          </Field>
          {testError === null ? null : (
            <Alert variant="danger" action={{ label: <Trans>重试</Trans>, onAction: onTest }}>
              <Trans>模型连接失败：{testError}</Trans>
            </Alert>
          )}
          {testResult === null ? null : (
            <Alert variant="success" action={{ label: <Trans>知道了</Trans>, onAction: onResetTest }}>
              <Trans>连接正常：{testResult}，支持 Agent 工具调用。</Trans>
            </Alert>
          )}
          {saved ? (
            <p role="status" className="text-sm text-ok-text">
              <Trans>模型设置已保存。</Trans>
            </p>
          ) : null}
          {disabledReason === undefined ? null : <p className="text-sm text-warn-text">{disabledReason}</p>}
        </div>
      )}
    </SettingsBlock>
  );
}

const MODEL_SKELETON_LABELS = ['4rem', '3.5rem', '5rem', '5rem'] as const;

type ProviderParameterObject = { [key: string]: JsonValue };

const RUNTIME_PROVIDER_PARAMETER_KEYS = new Set([
  'api_key',
  'base_url',
  'function_call',
  'functions',
  'messages',
  'model',
  'stream',
  'stream_options',
  'system',
  'tool_choice',
  'tools',
]);

function providerParameterObject(value: JsonValue | undefined): ProviderParameterObject | null {
  if (value === undefined || value === null || Array.isArray(value) || typeof value !== 'object') {
    return value === undefined ? {} : null;
  }
  return value;
}

function validateProviderParameterObject(parameters: ProviderParameterObject | null): string | null {
  if (parameters === null) return t`请输入 JSON 对象（键值对象）`;
  const reserved = Object.keys(parameters).find((key) =>
    RUNTIME_PROVIDER_PARAMETER_KEYS.has(key.toLowerCase()));
  if (reserved !== undefined) return t`${reserved} 由应用管理，请移除该项`;
  return null;
}

function setProviderParameter(
  parameters: ProviderParameterObject,
  key: string,
  value: JsonValue | undefined,
): ProviderParameterObject {
  const next = { ...parameters };
  if (value === undefined) delete next[key];
  else next[key] = value;
  return next;
}

function parameterNumber(parameters: ProviderParameterObject, key: string): number | undefined {
  const value = parameters[key];
  return typeof value === 'number' && Number.isFinite(value) ? value : undefined;
}

interface ProviderParametersEditorProps {
  readonly style: LlmParameterStyle;
  readonly parameters: ProviderParameterObject;
  readonly rawDraft: string | null;
  readonly rawError: string | null;
  readonly disabled: boolean;
  readonly onStyleChange: (style: LlmParameterStyle) => void;
  readonly onParametersChange: (parameters: ProviderParameterObject) => void;
  readonly onRawChange: (raw: string) => void;
}

function ProviderParametersEditor({
  style,
  parameters,
  rawDraft,
  rawError,
  disabled,
  onStyleChange,
  onParametersChange,
  onRawChange,
}: ProviderParametersEditorProps) {
  const stopKey = style === 'openai' ? 'stop' : 'stop_sequences';
  const stopValue = Array.isArray(parameters[stopKey])
    ? parameters[stopKey].filter((value): value is string => typeof value === 'string').join('\n')
    : '';
  const customCount = Object.keys(parameters).length;

  const update = (key: string, value: JsonValue | undefined) => {
    onParametersChange(setProviderParameter(parameters, key, value));
  };

  return (
    <details className="group overflow-hidden rounded-md border border-divider" data-provider-parameters="">
      <summary className="flex min-h-[var(--h-row)] cursor-pointer list-none flex-wrap items-center gap-x-3 gap-y-1 bg-surface-chrome px-4 py-2.5 transition-colors hover:bg-neutral-100">
        <span className="font-heading text-sm font-medium text-text"><Trans>请求参数</Trans></span>
        <span className="text-xs tabular-nums text-neutral-600" data-custom-parameter-count={customCount}>
          {customCount === 0 ? <Trans>使用提供方默认值</Trans> : <Trans>{customCount} 项自定义</Trans>}
        </span>
        <ChevronRight
          size={15}
          strokeWidth={1.5}
          aria-hidden="true"
          className="ml-auto flex-none transition-transform group-open:rotate-90"
        />
      </summary>

      <div className="flex flex-col gap-4 border-t border-divider p-4">
        <div className="flex flex-wrap items-end gap-4">
          <div className="flex min-w-0 flex-col gap-2">
            <p className="text-sm font-medium text-text"><Trans>接口格式</Trans></p>
            <Seg
              name="llm-parameter-style"
              size="sm"
              value={style}
              aria-label={t`请求参数格式`}
              options={[
                { value: 'openai' as const, label: 'OpenAI', disabled },
                { value: 'anthropic' as const, label: 'Anthropic', disabled },
              ]}
              onChange={onStyleChange}
            />
          </div>
          <Button
            size="sm"
            disabled={disabled || customCount === 0}
            onClick={() => onParametersChange({})}
          >
            <Trans>恢复提供方默认值</Trans>
          </Button>
        </div>

        <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
          <OptionalNumberParameter
            label={<Trans>Temperature</Trans>}
            value={parameterNumber(parameters, 'temperature')}
            min={0}
            max={style === 'openai' ? 2 : 1}
            step={0.1}
            disabled={disabled}
            onChange={(value) => update('temperature', value)}
          />
          <OptionalNumberParameter
            label={<Trans>Top P</Trans>}
            value={parameterNumber(parameters, 'top_p')}
            min={0}
            max={1}
            step={0.05}
            disabled={disabled}
            onChange={(value) => update('top_p', value)}
          />
        </div>
        <p className="text-sm leading-normal text-neutral-600">
          <Trans>Temperature 和 Top P 通常只需设置一个。</Trans>
        </p>

        <Field label={<Trans>停止序列</Trans>} hint={<Trans>每行一项，填写后会随请求发送。</Trans>}>
          {(control) => (
            <Textarea {...control} rows={2} value={stopValue} disabled={disabled}
              onChange={(event) => {
                const values = event.target.value.split(/\r?\n/u).map((value) => value.trim()).filter(Boolean);
                update(stopKey, values.length === 0 ? undefined : values);
              }} />
          )}
        </Field>

        <Field
          label={<Trans>完整参数 JSON</Trans>}
          hint={<Trans>API 密钥和私密请求头由上方的连接配置保管。</Trans>}
          error={rawError}
        >
          {(control) => (
            <Textarea {...control} rows={7} className="font-mono text-xs"
              value={rawDraft ?? JSON.stringify(parameters, null, 2)} disabled={disabled}
              onChange={(event) => onRawChange(event.target.value)} />
          )}
        </Field>
        <p className="text-sm leading-normal text-neutral-600">
          <Trans>模型、消息、工具和认证参数由应用管理，无需填写。</Trans>
        </p>
      </div>
    </details>
  );
}

function OptionalNumberParameter({
  label,
  value,
  min,
  max,
  step,
  disabled,
  onChange,
}: {
  readonly label: ReactNode;
  readonly value: number | undefined;
  readonly min?: number;
  readonly max?: number;
  readonly step: number;
  readonly disabled: boolean;
  readonly onChange: (value: number | undefined) => void;
}) {
  return (
    <Field label={label}>
      {(control) => (
        <Input {...control} type="number" value={value ?? ''} min={min} max={max} step={step}
          disabled={disabled} placeholder={t`提供方默认值`}
          onChange={(event) => {
            const raw = event.target.value;
            if (raw === '') onChange(undefined);
            else {
              const parsed = Number(raw);
              if (Number.isFinite(parsed)) onChange(parsed);
            }
          }} />
      )}
    </Field>
  );
}

interface RetentionRowProps {
  readonly current: AgentWorkspaceSettings;
  readonly disabled: boolean;
  readonly disabledReason: string | undefined;
  readonly applying: boolean;
  readonly onChange: (retention: AgentSessionRetention) => void;
  readonly onApplyNow: () => void;
}

function RetentionRow({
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
    ? t`当前策略为全部保留，无需清理`
    : applying
      ? t`正在按保留策略清理`
      : disabledReason;

  return (
    <>
      <SettingsRow
        label={<Trans>保留多久</Trans>}
        hint={<Trans>决定对话列表保留多久。成片和后台任务不会删除。</Trans>}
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
      {/* The sweep has no scheduler on the wire — see this file's header for
          why the frontend does not invent one. This button is its one
          trigger, and it is a confirmation away from deleting. */}
      <SettingsRow
        label={<Trans>立即清理</Trans>}
        hint={<Trans>新策略不会立即清理旧对话。现在清理会按上面的策略删除超出范围的对话。</Trans>}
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

interface VideoLengthRowProps {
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
function VideoLengthRow({ value, disabled, disabledReason, onCommit }: VideoLengthRowProps) {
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
      hint={<Trans>用于规划剪辑时长，不会裁切成片。离开输入框或按 Enter 保存。</Trans>}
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

interface StorageRowProps {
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
function StorageRow({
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
                <Trans>全部存在本机，不上传。</Trans>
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
