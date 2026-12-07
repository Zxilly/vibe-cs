import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { ChevronRight } from 'lucide-react';
import type { ReactNode } from 'react';

import { Button, Field, Input, Seg, Textarea } from '../../../design/primitives';
import type { JsonValue, LlmParameterStyle } from '../../../shared/desktop/dto';

export type ProviderParameterObject = { [key: string]: JsonValue };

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

export function providerParameterObject(value: JsonValue | undefined): ProviderParameterObject | null {
  if (value === undefined || value === null || Array.isArray(value) || typeof value !== 'object') {
    return value === undefined ? {} : null;
  }
  return value;
}

export function validateProviderParameterObject(parameters: ProviderParameterObject | null): string | null {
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

export interface ProviderParametersEditorProps {
  readonly style: LlmParameterStyle;
  readonly parameters: ProviderParameterObject;
  readonly rawDraft: string | null;
  readonly rawError: string | null;
  readonly disabled: boolean;
  readonly onStyleChange: (style: LlmParameterStyle) => void;
  readonly onParametersChange: (parameters: ProviderParameterObject) => void;
  readonly onRawChange: (raw: string) => void;
}

export function ProviderParametersEditor({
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
          <Trans>模型、消息、工具和认证参数由应用自动管理。</Trans>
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
