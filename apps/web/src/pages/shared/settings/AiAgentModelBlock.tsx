import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { useState } from 'react';

import { Skeleton } from '../../../design/data';
import { Alert } from '../../../design/feedback';
import { Button, Field, Input, Textarea } from '../../../design/primitives';
import type { JsonValue, LlmConfig } from '../../../shared/desktop/dto';
import {
  ProviderParametersEditor,
  providerParameterObject,
  validateProviderParameterObject,
} from './AiAgentProviderParameters';
import { SettingsBlock } from './settingsShared';

export interface ModelBlockProps {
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

const MODEL_SKELETON_LABELS = ['4rem', '3.5rem', '5rem', '5rem'] as const;

export function ModelBlock({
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
