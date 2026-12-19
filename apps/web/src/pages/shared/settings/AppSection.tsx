/*
 * pages/settings — 设置 · 应用.
 *
 * The artboard names this section and does not draw its rows, so what is in it
 * is decided by what `AppConfig` actually carries at the application level:
 * `locale` and `theme`.
 */

import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { useEffect, useState } from 'react';

import { Skeleton } from '../../../design/data';
import { Alert, toast } from '../../../design/feedback';
import { Seg } from '../../../design/primitives';
import { applyAppTheme, normalizeAppTheme, type AppTheme } from '../../../design/themeRuntime';
import { useAppConfig, useUpdateAppConfig } from '../../../data/config';
import type { AppConfig } from '../../../shared/desktop/dto';
import { SettingsBlock, SettingsRow } from './settingsShared';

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
  const [saved, setSaved] = useState(false);

  const current = config.data;
  const blocked = update.isPending;
  const blockedReason = blocked ? t`正在保存` : undefined;
  const write = (next: AppConfig) =>
    void update.mutateAsync(next)
      .then(() => {
        setSaved(true);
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
        setSaved(true);
        toast.success(t`主题已切换并保存`);
      })
      .catch(() => {
        applyAppTheme(previousTheme);
      });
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
                onChange={(locale) => write({ ...current, locale })}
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

            {update.isSuccess && saved ? (
              <p role="status" className="text-sm text-ok-text"><Trans>外观与语言设置已保存。</Trans></p>
            ) : null}
          </>
        )}
      </SettingsBlock>
    </div>
  );
}
