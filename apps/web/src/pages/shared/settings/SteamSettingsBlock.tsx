import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { useState } from 'react';

import { Skeleton } from '../../../design/data';
import { toast } from '../../../design/feedback';
import { Button, Field, Input } from '../../../design/primitives';
import type { AppConfig, SteamConfig } from '../../../shared/desktop/dto';
import { SettingsBlock, useReportSettingsDirty } from './settingsShared';

type SteamFieldName = 'steam_id' | 'web_api_key' | 'authentication_code' | 'known_share_code' | 'maximum_results';

export interface SteamSettingsBlockProps {
  readonly current: AppConfig | undefined;
  readonly loading: boolean;
  readonly blocked: boolean;
  readonly blockedReason: string | undefined;
  readonly saving: boolean;
  readonly onSave: (nextConfig: AppConfig) => Promise<unknown>;
}

export function SteamSettingsBlock({
  current,
  loading,
  blocked,
  blockedReason,
  saving,
  onSave,
}: SteamSettingsBlockProps) {
  const [steamDraft, setSteamDraft] = useState<SteamConfig | null>(null);
  const [maxResultsInput, setMaxResultsInput] = useState<string | null>(null);
  const [touchedFields, setTouchedFields] = useState<ReadonlySet<SteamFieldName>>(new Set());
  const [steamSaved, setSteamSaved] = useState(false);

  const steam = steamDraft ?? current?.steam ?? null;
  const maxResultsRaw = maxResultsInput ?? (steam === null ? '' : String(steam.maximum_results));
  const parsedMaxResults = Number(maxResultsRaw.trim());
  const maxResultsValid = maxResultsRaw.trim() !== ''
    && Number.isInteger(parsedMaxResults)
    && parsedMaxResults >= 1
    && parsedMaxResults <= 100;

  const markTouched = (field: SteamFieldName) => {
    setTouchedFields((prev) => (prev.has(field) ? prev : new Set([...prev, field])));
  };

  const steamIdError = steam === null
    ? null
    : !/^\d{17}$/u.test(steam.steam_id.trim())
      ? t`请输入 17 位数字 Steam ID（例如 76561198…）`
      : null;
  const webApiKeyError = steam === null
    ? null
    : (!(current?.steam_has_web_api_key ?? false) || steam.web_api_key.trim() !== '')
      && !/^[0-9a-f]{32}$/iu.test(steam.web_api_key.trim())
      ? t`请输入 32 位十六进制 Steam Web API 密钥`
      : null;
  const authCodeError = steam === null
    ? null
    : (!(current?.steam_has_authentication_code ?? false) || steam.authentication_code.trim() !== '')
      && !/^[A-Za-z0-9]{4}-[A-Za-z0-9]{5}-[A-Za-z0-9]{4}$/u.test(steam.authentication_code.trim())
      ? t`格式应为 XXXX-XXXXX-XXXX`
      : null;
  const shareCodeError = steam === null
    ? null
    : (!(current?.steam_has_share_code ?? false) || steam.known_share_code.trim() !== '')
      && !/^CSGO-(?:[A-Za-z0-9]{5}-){4}[A-Za-z0-9]{5}$/u.test(steam.known_share_code.trim())
      ? t`格式应为 CSGO-XXXXX-XXXXX-XXXXX-XXXXX-XXXXX`
      : null;
  const maxResultsError = steam === null
    ? null
    : !maxResultsValid
      ? t`请输入 1 到 100 之间的整数`
      : null;

  const steamInvalid = steam === null
    || steamIdError !== null
    || webApiKeyError !== null
    || authCodeError !== null
    || shareCodeError !== null
    || maxResultsError !== null;

  const steamDirty = current !== undefined && steam !== null && (
    steam.steam_id !== current.steam.steam_id
    || steam.web_api_key !== current.steam.web_api_key
    || steam.authentication_code !== current.steam.authentication_code
    || steam.known_share_code !== current.steam.known_share_code
    || (maxResultsInput !== null && maxResultsInput.trim() !== String(current.steam.maximum_results))
  );
  useReportSettingsDirty(steamDirty);

  const showFieldError = (field: SteamFieldName, error: string | null): string | null =>
    error !== null && (touchedFields.has(field) || steamDirty) ? error : null;

  const resetSteamDraft = () => {
    setSteamDraft(null);
    setMaxResultsInput(null);
    setTouchedFields(new Set());
  };

  return (
    <SettingsBlock
      id="steam"
      title={<Trans>Steam 下载</Trans>}
      description={<Trans>连接 Valve 比赛历史，用于同步最近对局并下载仍在保留期内的回放。</Trans>}
    >
      {current === undefined || steam === null ? (
        loading ? <Skeleton /> : null
      ) : (
        <div className="flex flex-col gap-3">
          <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
            {(() => {
              const err = showFieldError('steam_id', steamIdError);
              return (
                <Field label={<Trans>Steam ID</Trans>} required {...(err === null ? {} : { error: err })}>
                  {(control) => (
                    <Input
                      {...control}
                      value={steam.steam_id}
                      disabled={blocked}
                      invalid={err !== null}
                      inputMode="numeric"
                      placeholder="76561198…"
                      onChange={(event) => {
                        setSteamSaved(false);
                        setSteamDraft({ ...steam, steam_id: event.target.value });
                      }}
                      onBlur={() => markTouched('steam_id')}
                    />
                  )}
                </Field>
              );
            })()}
            {(() => {
              const err = showFieldError('web_api_key', webApiKeyError);
              return (
                <Field
                  label={<Trans>Steam Web API 密钥</Trans>}
                  required={!current.steam_has_web_api_key}
                  hint={current.steam_has_web_api_key ? <Trans>留空会保留已经安全保存的密钥。</Trans> : undefined}
                  {...(err === null ? {} : { error: err })}
                >
                  {(control) => (
                    <Input
                      {...control}
                      type="password"
                      value={steam.web_api_key}
                      disabled={blocked}
                      invalid={err !== null}
                      placeholder={current.steam_has_web_api_key ? '••••••••' : t`32 位十六进制密钥`}
                      autoComplete="new-password"
                      onChange={(event) => {
                        setSteamSaved(false);
                        setSteamDraft({ ...steam, web_api_key: event.target.value });
                      }}
                      onBlur={() => markTouched('web_api_key')}
                    />
                  )}
                </Field>
              );
            })()}
            {(() => {
              const err = showFieldError('authentication_code', authCodeError);
              return (
                <Field
                  label={<Trans>Steam 验证码</Trans>}
                  required={!current.steam_has_authentication_code}
                  hint={current.steam_has_authentication_code
                    ? <Trans>留空保留已保存的验证码。新验证码格式为 XXXX-XXXXX-XXXX。</Trans>
                    : <Trans>Steam 的比赛历史验证码，格式为 XXXX-XXXXX-XXXX。</Trans>}
                  {...(err === null ? {} : { error: err })}
                >
                  {(control) => (
                    <Input
                      {...control}
                      type="password"
                      value={steam.authentication_code}
                      autoComplete="new-password"
                      disabled={blocked}
                      invalid={err !== null}
                      placeholder={current.steam_has_authentication_code ? '••••-•••••-••••' : 'XXXX-XXXXX-XXXX'}
                      onChange={(event) => {
                        setSteamSaved(false);
                        setSteamDraft({ ...steam, authentication_code: event.target.value });
                      }}
                      onBlur={() => markTouched('authentication_code')}
                    />
                  )}
                </Field>
              );
            })()}
            {(() => {
              const err = showFieldError('known_share_code', shareCodeError);
              return (
                <Field
                  label={<Trans>最近分享代码</Trans>}
                  required={!current.steam_has_share_code}
                  hint={current.steam_has_share_code
                    ? <Trans>留空保留已保存的分享代码。填写新代码后从该场比赛继续同步。</Trans>
                    : <Trans>从 CS2 最近比赛复制一条分享代码，服务会从它继续同步。</Trans>}
                  {...(err === null ? {} : { error: err })}
                >
                  {(control) => (
                    <Input
                      {...control}
                      type="password"
                      value={steam.known_share_code}
                      autoComplete="new-password"
                      disabled={blocked}
                      invalid={err !== null}
                      placeholder={current.steam_has_share_code ? 'CSGO-•••••-•••••-•••••-•••••-•••••' : 'CSGO-…'}
                      onChange={(event) => {
                        setSteamSaved(false);
                        setSteamDraft({ ...steam, known_share_code: event.target.value });
                      }}
                      onBlur={() => markTouched('known_share_code')}
                    />
                  )}
                </Field>
              );
            })()}
            {(() => {
              const err = showFieldError('maximum_results', maxResultsError);
              return (
                <Field
                  label={<Trans>每次最多同步</Trans>}
                  hint={<Trans>可填写 1 到 100 场。</Trans>}
                  {...(err === null ? {} : { error: err })}
                >
                  {(control) => (
                    <Input
                      {...control}
                      type="number"
                      min={1}
                      max={100}
                      value={maxResultsRaw}
                      disabled={blocked}
                      invalid={err !== null}
                      onChange={(event) => {
                        setSteamSaved(false);
                        const raw = event.target.value;
                        setMaxResultsInput(raw);
                        const parsed = Number(raw.trim());
                        if (raw.trim() !== '' && Number.isInteger(parsed)) {
                          setSteamDraft({ ...steam, maximum_results: parsed });
                        }
                      }}
                      onBlur={() => markTouched('maximum_results')}
                    />
                  )}
                </Field>
              );
            })()}
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <Button
              variant="primary"
              size="sm"
              disabled={blocked || steamInvalid || !steamDirty}
              {...(steamInvalid
                ? { disabledReason: t`请修正上方标注的 Steam 配置字段` }
                : !steamDirty
                  ? { disabledReason: t`没有未保存的更改` }
                  : blockedReason === undefined
                    ? {}
                    : { disabledReason: blockedReason })}
              onClick={() => {
                const nextSteam: SteamConfig = {
                  ...steam,
                  maximum_results: parsedMaxResults,
                };
                void onSave({ ...current, steam: nextSteam })
                  .then(() => {
                    resetSteamDraft();
                    setSteamSaved(true);
                    toast.success(t`Steam 设置已保存`);
                  })
                  .catch(() => undefined);
              }}
            >
              {saving ? <Trans>正在保存</Trans> : <Trans>保存 Steam 设置</Trans>}
            </Button>
            {steamDirty ? (
              <Button size="sm" variant="ghost" disabled={blocked} onClick={resetSteamDraft}>
                <Trans>还原</Trans>
              </Button>
            ) : null}
            {steamSaved && !steamDirty ? (
              <span role="status" className="text-sm text-ok-text">
                <Trans>Steam 设置已保存。</Trans>
              </span>
            ) : null}
          </div>
        </div>
      )}
    </SettingsBlock>
  );
}
