/*
 * pages/settings — 设置 · 文件与资料库.
 *
 *   数据目录      where everything this app writes goes, and what it is using
 *   监听目录      the folders watched for new Demos
 *
 * ── 数据目录 is one setting, and everything derives from it ───────────────
 *
 * Recordings, exports, proxies, the database — all of it lives under
 * `data_dir`. That is why 「游戏与录制」's 录制输出目录 row points here rather
 * than offering a second picker: two controls writing one field is how they end
 * up showing different values.
 *
 * Changing it does **not** move what is already there. The service starts using
 * the new location; the old files stay where they are. That is stated on the
 * row, because a settings change that silently orphans a library is the kind of
 * thing a user finds out about a week later.
 *
 * ── 监听目录 goes through its own hook, and not because of the route ─────
 *
 * There is no separate route: `useSetDemoWatchPaths` is a config PUT like
 * every other write here. What it adds is the *invalidation* — it refreshes
 * `qk.demos.all` as well as the config, because changing the watched folders
 * changes which Demos the library will have. A plain `useUpdateAppConfig`
 * would save the list and leave the library showing the old one until
 * something else happened to invalidate it.
 *
 * Duplicate folders are rejected before the round trip by `rejectWatchPath`,
 * which normalises Windows paths — two entries differing only by case or a
 * trailing separator name one folder, and 「移除」 would then take the wrong
 * row.
 */

import { t } from '@lingui/core/macro';
import { Plural, Trans } from '@lingui/react/macro';
import { useState } from 'react';

import { Skeleton } from '../../../design/data';
import { Dialog, Alert, toast } from '../../../design/feedback';
import { Button, Field, Input } from '../../../design/primitives';
import {
  rejectWatchPath,
  useAppConfig,
  useSetDemoWatchPaths,
  useStorageStatus,
  useUpdateAppConfig,
} from '../../../data/config';
import { dataErrorMessage } from '../../../data/errors';
import { useNativeShell, useNativeShellAction, useOpenDirectory } from '../../../data/nativeShell';
import type { SteamConfig } from '../../../shared/desktop/dto';
import { formatBytes, PathReadout, SettingsBlock, SettingsRow, useReportSettingsDirty } from './settingsShared';

type SteamFieldName = 'steam_id' | 'web_api_key' | 'authentication_code' | 'known_share_code' | 'maximum_results';

export function FilesSection() {
  const config = useAppConfig();
  const storage = useStorageStatus();
  const update = useUpdateAppConfig();
  const setWatchPaths = useSetDemoWatchPaths();
  const shell = useNativeShell();
  const openDirectory = useOpenDirectory();
  const shellAction = useNativeShellAction();
  const [picking, setPicking] = useState(false);
  const [movingTo, setMovingTo] = useState<string | null>(null);
  const [moveError, setMoveError] = useState<string | null>(null);
  const [steamDraft, setSteamDraft] = useState<SteamConfig | null>(null);
  const [maxResultsInput, setMaxResultsInput] = useState<string | null>(null);
  const [touchedFields, setTouchedFields] = useState<ReadonlySet<SteamFieldName>>(new Set());
  const [steamSaved, setSteamSaved] = useState(false);

  const current = config.data;
  const busy = update.isPending || setWatchPaths.isPending || picking;
  const blocked = busy;
  const blockedReason = blocked ? t`正在处理` : undefined;

  const watchPaths = current?.demo_watch_paths ?? [];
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
    <div className="flex flex-col">
      {config.isError ? (
        <Alert className="mb-4" variant="danger" action={{ label: <Trans>重试</Trans>, onAction: () => void config.refetch() }}>
          <Trans>无法读取设置，请重试。</Trans>
        </Alert>
      ) : null}
      {update.isError || setWatchPaths.isError ? (
        <Alert
          className="mb-4"
          variant="danger"
          action={{
            label: <Trans>知道了</Trans>,
            onAction: () => {
              update.reset();
              setWatchPaths.reset();
            },
          }}
        >
          <Trans>设置未能保存，请重新修改并保存。</Trans>
        </Alert>
      ) : null}

      <SettingsBlock
        id="storage"
        title={<Trans>数据目录</Trans>}
        description={<Trans>录制结果、导出成片和应用自己的数据都放在这里。</Trans>}
      >
        {current === undefined ? (
          config.isPending ? <Skeleton /> : null
        ) : (
          <>
            <SettingsRow
              label={<Trans>位置</Trans>}
              hint={
                <Trans>
                  更改后仅影响新文件，已有文件保持原位。
                </Trans>
              }
              {...(blockedReason === undefined ? {} : { disabledReason: blockedReason })}
            >
              <div className="flex items-center gap-2.5">
                <Button
                  variant="secondary"
                  size="sm"
                  {...shellAction.buttonProps}
                  onClick={() => openDirectory(current.data_dir)}
                >
                  <Trans>打开目录</Trans>
                </Button>
                <Button
                  variant="secondary"
                  size="sm"
                  {...(shellAction.available
                    ? { disabled: blocked, ...(blockedReason === undefined ? {} : { disabledReason: blockedReason }) }
                    : shellAction.buttonProps)}
                  onClick={() => {
                    setPicking(true);
                    void shell
                      .chooseDirectories({ title: t`选择数据目录`, multiple: false })
                      .then((paths) => {
                        const [path] = paths;
                        if (path !== undefined && path !== current.data_dir) {
                          setMoveError(null);
                          setMovingTo(path);
                        }
                      })
                      .catch(() => {
                        toast.error(t`无法打开目录选择器，请重试。`);
                      })
                      .finally(() => setPicking(false));
                  }}
                >
                  <Trans>更改</Trans>
                </Button>
              </div>
            </SettingsRow>
            <PathReadout path={current.data_dir} empty={<Trans>还没有设置</Trans>} />

            <SettingsRow
              label={<Trans>占用</Trans>}
            >
              {storage.isPending ? (
                <Skeleton width="10rem" />
              ) : storage.data === undefined ? (
                <span className="text-xs text-neutral-600">
                  <Trans>读不到占用统计</Trans>
                </span>
              ) : (
                <span className="font-mono text-xs tabular-nums text-neutral-700" data-storage-usage="">
                  <Trans>
                    已用 {formatBytes(storage.data.directory_bytes)} · 可用{' '}
                    {formatBytes(storage.data.filesystem_available_bytes)}
                  </Trans>
                </span>
              )}
            </SettingsRow>
            {storage.data?.scan_complete === false ? (
              <p className="text-sm leading-normal text-neutral-600">
                {/* The service says when it stopped counting. Printing the
                    partial total as if it were complete would understate the
                    usage on exactly the libraries where it matters. */}
                <Trans>目录太大，这次只统计了一部分，实际占用比上面多。</Trans>
              </p>
            ) : null}
          </>
        )}
      </SettingsBlock>

      <SettingsBlock
        id="watch-folders"
        title={<Trans>监听目录</Trans>}
        description={<Trans>自动导入这些目录中的新 Demo。</Trans>}
      >
        {current === undefined ? (
          config.isPending ? <Skeleton /> : null
        ) : (
          <>
            {watchPaths.length === 0 ? (
              <p className="text-sm leading-normal text-neutral-600">
                <Trans>尚未设置监听目录。</Trans>
              </p>
            ) : (
              <ul className="flex flex-col gap-2">
                {watchPaths.map((path) => (
                  <li
                    key={path}
                    className="flex items-center justify-between gap-3 rounded-md border border-divider bg-neutral-100 px-3 py-2"
                    data-watch-path={path}
                  >
                    <PathReadout path={path} empty={null} />
                    <Button
                      variant="ghost"
                      size="sm"
                      disabled={blocked}
                      disabledReason={blockedReason ?? t`正在保存`}
                      onClick={() => {
                        if (current === undefined) return;
                        void setWatchPaths
                          .mutateAsync({
                            config: current,
                            paths: watchPaths.filter((each) => each !== path),
                          })
                          .catch(() => undefined);
                      }}
                    >
                      <Trans>移除</Trans>
                    </Button>
                  </li>
                ))}
              </ul>
            )}
            <div>
              <Button
                variant="secondary"
                size="sm"
                {...(shellAction.available
                  ? { disabled: blocked, ...(blockedReason === undefined ? {} : { disabledReason: blockedReason }) }
                  : shellAction.buttonProps)}
                onClick={() => {
                  setPicking(true);
                  void shell
                    .chooseDirectories({ title: t`选择要监听的目录`, multiple: true })
                    .then((paths) => {
                      /* `rejectWatchPath` rather than `includes`: on Windows
                         two strings differing only by case or a trailing
                         separator are the same folder, and the picker has no
                         idea what the list already holds. */
                      const added: string[] = [];
                      for (const path of paths) {
                        if (rejectWatchPath(path, [...watchPaths, ...added]) === null) added.push(path);
                      }
                      if (added.length > 0) {
                        void setWatchPaths
                          .mutateAsync({ config: current, paths: [...watchPaths, ...added] })
                          .catch(() => undefined);
                      } else if (paths.length > 0) {
                        toast.info(t`所选目录已在监听列表中`);
                      }
                    })
                    .catch(() => {
                      toast.error(t`无法打开目录选择器，请重试。`);
                    })
                    .finally(() => setPicking(false));
                }}
              >
                <Trans>添加目录</Trans>
              </Button>
            </div>
            <p className="text-sm leading-normal text-neutral-600">
              <Plural
                value={watchPaths.length}
                _0="目前不会自动发现任何 Demo。"
                other="这 # 个目录里的新 Demo 会自动进入资料库。"
              />
            </p>
          </>
        )}
      </SettingsBlock>

      <SettingsBlock
        id="steam"
        title={<Trans>Steam 下载</Trans>}
        description={<Trans>连接 Valve 比赛历史，用于同步最近对局并下载仍在保留期内的回放。</Trans>}
      >
        {current === undefined || steam === null ? (
          config.isPending ? <Skeleton /> : null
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
                  void update
                    .mutateAsync({ ...current, steam: nextSteam })
                    .then(() => {
                      resetSteamDraft();
                      setSteamSaved(true);
                      toast.success(t`Steam 设置已保存`);
                    })
                    .catch(() => undefined);
                }}
              >
                {update.isPending ? <Trans>正在保存</Trans> : <Trans>保存 Steam 设置</Trans>}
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

      <Dialog
        open={movingTo !== null}
        title={<Trans>把数据目录改到这里？</Trans>}
        confirmLabel={<Trans>改为这个目录</Trans>}
        busy={update.isPending}
        onConfirm={() => {
          if (current === undefined || movingTo === null) return;
          setMoveError(null);
          void update
            .mutateAsync({ ...current, data_dir: movingTo })
            .then(() => {
              toast.success(t`数据目录已更新`, { description: movingTo });
              setMovingTo(null);
              setMoveError(null);
            })
            .catch((cause: unknown) => {
              setMoveError(dataErrorMessage(cause) ?? t`数据目录未能更新，请重试。`);
            });
        }}
        onClose={() => {
          setMovingTo(null);
          setMoveError(null);
          update.reset();
        }}
      >
        <div className="flex flex-col gap-3">
          <p>
            <Trans>
              新文件会写到 {movingTo}。旧目录里的录制结果、成片和索引不会移动，
              资料库记录仍指向原位置。
            </Trans>
          </p>
          {moveError === null ? null : (
            <Alert variant="danger" onDismiss={() => setMoveError(null)}>
              {moveError}
            </Alert>
          )}
        </div>
      </Dialog>
    </div>
  );
}
