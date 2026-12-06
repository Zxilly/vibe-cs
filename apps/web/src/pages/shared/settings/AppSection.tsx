/*
 * pages/settings — 设置 · 应用.
 *
 * The artboard names this section and does not draw its rows, so what is in it
 * is decided by what `AppConfig` actually carries at the application level:
 * `locale`, `theme`, `update_manifest_url`. Three fields, three rows, nothing
 * invented around them.
 *
 * ── 语言 and 主题 write through and take effect at the next read ──────────
 *
 * Both are stored settings, and both are *also* live UI state that the shell
 * already owns — `app/` picks the locale for Lingui and the theme for the
 * `data-theme` attribute. This section writes the stored value; it does not
 * reach into the shell to switch the running app, because two writers for one
 * piece of state is how they end up disagreeing.
 *
 * That is a real limitation and it is stated on screen: the change is saved,
 * and it applies the next time the app starts. Silently doing half of it would
 * be worse than saying which half.
 *
 * ── 更新源 ────────────────────────────────────────────────────────────────
 *
 * `update_manifest_url` is an administrator-controlled HTTPS manifest for
 * manual update checks. Empty means "no manifest", which is the default and a
 * legitimate answer — so the field is optional and the hint says what an empty
 * value means rather than leaving a blank box to be interpreted.
 */

import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { useEffect, useState } from 'react';

import { Skeleton } from '../../../design/data';
import { Alert, toast } from '../../../design/feedback';
import { Seg, Input, Button } from '../../../design/primitives';
import { applyAppTheme, normalizeAppTheme, type AppTheme } from '../../../design/themeRuntime';
import { useAppConfig, useUpdateAppConfig } from '../../../data/config';
import type { AppConfig } from '../../../shared/desktop/dto';
import { SettingsBlock, SettingsRow, useReportSettingsDirty } from './settingsShared';

/** The two Lingui catalogues that exist. A third would need a catalogue first. */
const LOCALES = [
  // lint-copy-ok: endonyms. A language picker whose options are translated into
  // the language currently active shows the reader only the names they cannot
  // read — the one place where not translating is the accessible choice.
  { value: 'zh-CN', label: '简体中文' },
  { value: 'en-US', label: 'English' },
] as const;

export function AppSection() {
  const config = useAppConfig();
  const update = useUpdateAppConfig();
  const [manifestDraft, setManifestDraft] = useState<string | null>(null);
  const [lastSavedBlock, setLastSavedBlock] = useState<'appearance' | 'updates' | null>(null);

  const current = config.data;
  const blocked = update.isPending;
  const blockedReason = blocked ? t`正在保存` : undefined;
  const write = (next: AppConfig, block: 'appearance' | 'updates') =>
    void update.mutateAsync(next)
      .then(() => {
        setLastSavedBlock(block);
        toast.success(t`设置已保存`);
      })
      .catch(() => undefined);

  const currentTheme = current?.theme;
  useEffect(() => {
    if (currentTheme !== undefined) applyAppTheme(currentTheme);
  }, [currentTheme]);

  const applyAndSaveTheme = (theme: AppTheme) => {
    if (current === undefined) return;
    const previousTheme = current.theme;
    applyAppTheme(theme);
    void update.mutateAsync({ ...current, theme })
      .then(() => {
        setLastSavedBlock('appearance');
        toast.success(t`主题已切换并保存`);
      })
      .catch(() => {
        applyAppTheme(previousTheme);
      });
  };

  const manifest = manifestDraft ?? current?.update_manifest_url ?? '';
  const manifestInvalid = manifest.trim() !== '' && !isHttpsUrl(manifest.trim());
  const manifestDirty = current !== undefined && manifest.trim() !== current.update_manifest_url;
  useReportSettingsDirty(manifestDirty);

  const saveManifest = () => {
    if (current === undefined || manifestInvalid || !manifestDirty || blocked) return;
    void update.mutateAsync({ ...current, update_manifest_url: manifest.trim() })
      .then(() => {
        setManifestDraft(null);
        setLastSavedBlock('updates');
        toast.success(t`更新源设置已保存`);
      })
      .catch(() => undefined);
  };

  return (
    <div className="flex flex-col">
      {config.isError ? (
        <Alert className="mb-4" variant="danger" action={{ label: <Trans>重试</Trans>, onAction: () => void config.refetch() }}>
          <Trans>无法读取设置，请重试。</Trans>
        </Alert>
      ) : null}
      {update.isError ? (
        <Alert className="mb-4" variant="danger" action={{ label: <Trans>知道了</Trans>, onAction: () => update.reset() }}>
          <Trans>设置未能保存，请重新修改并保存。</Trans>
        </Alert>
      ) : null}

      <SettingsBlock id="appearance" title={<Trans>外观与语言</Trans>}>
        {current === undefined ? (
          config.isPending ? <Skeleton /> : null
        ) : (
          <>
            <SettingsRow
              label={<Trans>语言</Trans>}
              hint={<Trans>下次启动应用时生效。</Trans>}
              {...(blockedReason === undefined ? {} : { disabledReason: blockedReason })}
            >
              <Seg
                name="app-locale"
                size="sm"
                value={current.locale}
                aria-label={t`界面语言`}
                options={LOCALES.map((locale) => ({
                  value: locale.value,
                  label: locale.label,
                  disabled: blocked,
                }))}
                onChange={(locale) => write({ ...current, locale }, 'appearance')}
              />
            </SettingsRow>

            <SettingsRow
              label={<Trans>主题</Trans>}
              hint={<Trans>切换后立即生效，跟随系统会自动适配操作系统深浅色。</Trans>}
              {...(blockedReason === undefined ? {} : { disabledReason: blockedReason })}
            >
              <Seg
                name="app-theme"
                size="sm"
                value={normalizeAppTheme(current.theme)}
                aria-label={t`主题`}
                options={[
                  { value: 'system', label: <Trans>跟随系统</Trans>, disabled: blocked },
                  { value: 'light', label: <Trans>浅色</Trans>, disabled: blocked },
                  { value: 'dark', label: <Trans>深色</Trans>, disabled: blocked },
                ]}
                onChange={applyAndSaveTheme}
              />
            </SettingsRow>

            {update.isSuccess && lastSavedBlock === 'appearance' ? (
              <p role="status" className="text-sm text-ok-text"><Trans>外观与语言设置已保存。</Trans></p>
            ) : null}
          </>
        )}
      </SettingsBlock>

      <SettingsBlock id="updates" title={<Trans>更新</Trans>}>
        {current === undefined ? (
          config.isPending ? <Skeleton /> : null
        ) : (
          <SettingsRow
            label={<Trans>更新源</Trans>}
            hint={
              <Trans>
                HTTPS 更新清单地址，留空时不检查更新。
              </Trans>
            }
            {...(blockedReason === undefined ? {} : { disabledReason: blockedReason })}
          >
            <div className="flex min-w-0 flex-1 flex-col gap-2">
              <Input
                value={manifest}
                disabled={blocked}
                data-setting="update-manifest"
                aria-label={t`更新源地址`}
                aria-describedby={manifestInvalid ? 'update-manifest-error' : 'update-manifest-hint'}
                placeholder="https://"
                autoComplete="url"
                spellCheck={false}
                invalid={manifestInvalid}
                onChange={(event) => {
                  setManifestDraft(event.target.value);
                  if (lastSavedBlock === 'updates') setLastSavedBlock(null);
                }}
                onBlur={saveManifest}
                onKeyDown={(event) => { if (event.key === 'Enter') saveManifest(); }}
              />
              {manifestInvalid ? (
                <p id="update-manifest-error" role="alert" className="text-base leading-normal text-fail-text">
                  <Trans>只接受 https:// 开头的完整地址，例如 https://example.com/manifest.json。</Trans>
                </p>
              ) : null}
              <div className="flex flex-wrap items-center justify-between gap-2">
                <p id="update-manifest-hint" className="text-base text-neutral-600">
                  <Trans>离开输入框或按 Enter 保存。</Trans>
                </p>
                <div className="flex items-center gap-2">
                  {manifestDirty ? (
                    <Button
                      size="sm"
                      variant="ghost"
                      disabled={blocked}
                      onClick={() => setManifestDraft(null)}
                    >
                      <Trans>还原</Trans>
                    </Button>
                  ) : null}
                  <Button
                    size="sm"
                    variant="secondary"
                    disabled={blocked || manifestInvalid || !manifestDirty}
                    disabledReason={
                      blocked
                        ? blockedReason
                        : manifestInvalid
                          ? t`请输入有效的 https:// 地址`
                          : !manifestDirty
                            ? t`没有未保存的更改`
                            : undefined
                    }
                    onClick={saveManifest}
                  >
                    {blocked ? <Trans>正在保存</Trans> : <Trans>保存</Trans>}
                  </Button>
                </div>
              </div>
              {update.isSuccess && lastSavedBlock === 'updates' && manifestDraft === null ? (
                <p role="status" className="text-base text-ok-text"><Trans>设置已保存。</Trans></p>
              ) : null}
            </div>
          </SettingsRow>
        )}
      </SettingsBlock>
    </div>
  );
}

function isHttpsUrl(value: string): boolean {
  if (!value.startsWith('https://')) return false;
  try {
    const url = new URL(value);
    return url.protocol === 'https:' && url.hostname !== '';
  } catch {
    return false;
  }
}
