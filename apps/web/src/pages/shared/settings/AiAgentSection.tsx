import { t } from '@lingui/core/macro';
import { Plural, Trans } from '@lingui/react/macro';
import { useState } from 'react';

import { useAppConfig, useTestLlm, useUpdateAppConfig } from '../../../data/config';
import { dataErrorMessage, toDataError } from '../../../data/errors';
import { useAgentSessionList, useClearAgentSessions } from '../../../data/sessions';
import { Alert, Dialog, toast } from '../../../design/feedback';
import { Button } from '../../../design/primitives';
import type { LlmConfig } from '../../../shared/desktop/dto';
import { ModelBlock } from './AiAgentModelBlock';
import { SettingsBlock, SettingsRow, useReportSettingsDirty } from './settingsShared';

export function AiAgentSection() {
  const config = useAppConfig();
  const updateConfig = useUpdateAppConfig();
  const testLlm = useTestLlm();
  const sessions = useAgentSessionList({ limit: 1 });
  const clearSessions = useClearAgentSessions();

  const [confirmClearOpen, setConfirmClearOpen] = useState(false);
  const [confirmError, setConfirmError] = useState<string | null>(null);
  const [writeError, setWriteError] = useState<string | null>(null);
  const [removed, setRemoved] = useState<number | null>(null);
  const [llmDraft, setLlmDraft] = useState<LlmConfig | null>(null);
  const [clearApiKey, setClearApiKey] = useState(false);
  const [modelSaved, setModelSaved] = useState(false);

  const llmDirty = config.data !== undefined && (
    clearApiKey
    || (llmDraft !== null && JSON.stringify(llmDraft) !== JSON.stringify(config.data.llm))
  );
  useReportSettingsDirty(llmDirty);

  const sessionCount = sessions.data?.total ?? null;
  const clearDisabled = sessions.isPending || clearSessions.isPending || sessionCount === 0;
  const clearDisabledReason = sessions.isPending
    ? t`正在读取对话记录`
    : clearSessions.isPending
      ? t`正在清空对话`
      : sessionCount === 0
        ? t`当前没有可清空的对话`
        : undefined;

  const runClear = async () => {
    setConfirmError(null);
    setWriteError(null);
    try {
      const result = await clearSessions.mutateAsync();
      setRemoved(result.removed_sessions);
      setConfirmClearOpen(false);
    } catch (cause) {
      setConfirmError(dataErrorMessage(cause) ?? t`清空没有成功`);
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
            onAction: () => setWriteError(null),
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
            onAction: () => setRemoved(null),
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

      <SettingsBlock id="conversations" title={<Trans>对话历史</Trans>}>
        <SettingsRow
          label={<Trans>清空历史对话</Trans>}
          hint={sessionCount === null
            ? <Trans>仅清空聊天记录，不会删除已创建的作品、素材或成片。</Trans>
            : <Plural value={sessionCount} other="当前共 # 条对话；仅清空聊天记录，不会删除作品与成片。" />}
        >
          <Button
            size="sm"
            variant="secondary"
            data-setting-action="clear"
            disabled={clearDisabled}
            {...(clearDisabled && clearDisabledReason !== undefined ? { disabledReason: clearDisabledReason } : {})}
            onClick={() => {
              setConfirmError(null);
              setConfirmClearOpen(true);
            }}
          >
            <Trans>清空对话</Trans>
          </Button>
        </SettingsRow>
      </SettingsBlock>

      <Dialog
        open={confirmClearOpen}
        tone="destructive"
        title={<Trans>清空全部历史对话？</Trans>}
        confirmLabel={<Trans>确认清空</Trans>}
        busy={clearSessions.isPending}
        onConfirm={() => void runClear()}
        onClose={() => {
          if (!clearSessions.isPending) setConfirmClearOpen(false);
        }}
      >
        <div className="flex flex-col gap-3">
          <p>
            <Trans>清空后无法恢复，但已创建的作品、时间线和导出的视频不会受影响。</Trans>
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
