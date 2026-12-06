import { t } from '@lingui/core/macro';
import { Plural, Trans } from '@lingui/react/macro';
import { X } from 'lucide-react';
import { useEffect, useState } from 'react';

import { Dialog, Alert } from '../../../design/feedback';
import { Button } from '../../../design/primitives';
import { chooseLocalFiles, subscribeLocalFileDrop } from '../../../shared/desktop/dialog';
import type { ScanResult } from '../../../shared/desktop/dto';

export interface ImportDemoDialogProps {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly onImport: (paths: readonly string[]) => Promise<ScanResult>;
  readonly importing: boolean;
  readonly error: string | null;
}

/** Native paths keep match-sized files out of WebView memory and the IPC body. */
export function ImportDemoDialog({ open, onClose, onImport, importing, error }: ImportDemoDialogProps) {
  const [staged, setStaged] = useState<readonly string[]>([]);
  const [pickerError, setPickerError] = useState<string | null>(null);
  const [result, setResult] = useState<ScanResult | null>(null);

  const mergePaths = (incoming: readonly string[], mode: 'replace' | 'append') => {
    setStaged((current) => {
      if (mode === 'replace') return [...new Set(incoming)];
      const seen = new Set(current);
      const next = [...current];
      for (const path of incoming) {
        if (!seen.has(path)) {
          seen.add(path);
          next.push(path);
        }
      }
      return next;
    });
  };

  useEffect(() => {
    if (!open || importing) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void subscribeLocalFileDrop((paths) => {
      mergePaths(paths, 'append');
      setPickerError(null);
      setResult(null);
    }).then((stop) => {
      if (disposed) stop();
      else unlisten = stop;
    }).catch(() => {
      if (!disposed) setPickerError(t`无法接收拖入的文件，请使用“选择文件”。`);
    });
    return () => { disposed = true; unlisten?.(); };
  }, [open, importing]);

  const close = () => {
    setStaged([]);
    setPickerError(null);
    setResult(null);
    onClose();
  };

  const choose = async (mode: 'replace' | 'append' = 'replace') => {
    try {
      const paths = await chooseLocalFiles({
        title: t`选择要导入的 Demo 文件`,
        filters: [{ name: 'CS2 Demo', extensions: ['dem', 'zip'] }],
      });
      if (paths.length > 0) {
        mergePaths(paths, mode);
        setResult(null);
      }
      setPickerError(null);
    } catch {
      setPickerError(t`无法打开文件选择器，请重试。`);
    }
  };

  const confirm = () => {
    if (staged.length === 0) { void choose(); return; }
    setResult(null);
    void onImport(staged).then((outcome) => {
      if (outcome.errors.length > 0) setResult(outcome);
      else close();
    }, () => {
      // Keep the chosen paths for the mutation's in-place retry.
    });
  };

  return (
    <Dialog
      open={open}
      title={<Trans>导入 Demo</Trans>}
      onClose={close}
      busy={importing}
      confirmLabel={staged.length === 0
        ? <Trans>选择文件</Trans>
        : <Plural value={staged.length} other="导入 # 个文件" />}
      onConfirm={confirm}
    >
      <div className="flex flex-col gap-3">
        {staged.length === 0 ? (
          <button
            type="button"
            data-import-dropzone
            disabled={importing}
            onClick={() => { void choose('replace'); }}
            className="grid min-h-[74px] w-full cursor-pointer place-items-center rounded-md border border-dashed border-neutral-400 p-4 text-center text-sm text-neutral-600 transition-colors hover:border-accent hover:bg-neutral-100 hover:text-text disabled:cursor-not-allowed disabled:opacity-45"
          >
            <Trans>把 .dem 或 .zip 拖到这里，或点击选择文件</Trans>
          </button>
        ) : (
          <div data-import-dropzone className="flex flex-col gap-2 rounded-md border border-dashed border-neutral-400 p-3">
            <ul className="flex max-h-40 flex-col gap-1 overflow-y-auto text-sm text-text">
              {staged.map((path) => {
                const name = path.split(/[\\/]/u).at(-1) ?? path;
                return (
                  <li key={path} className="flex items-center justify-between gap-2 rounded-sm px-1.5 py-1 hover:bg-neutral-100">
                    <span className="min-w-0 truncate font-mono text-xs" title={path}>{name}</span>
                    <Button
                      size="sm"
                      variant="ghost"
                      icon
                      disabled={importing}
                      aria-label={t`移除 ${name}`}
                      onClick={() => {
                        setStaged((current) => current.filter((entry) => entry !== path));
                        setResult(null);
                      }}
                    >
                      <X className="size-3.5" aria-hidden="true" />
                    </Button>
                  </li>
                );
              })}
            </ul>
          </div>
        )}
        <p className="text-base leading-normal text-neutral-600">
          <Trans>相同内容的文件不会重复导入。</Trans>
        </p>
        {staged.length > 0 ? (
          <div className="flex flex-wrap items-center gap-2">
            <Button size="sm" variant="ghost" disabled={importing} onClick={() => { void choose('append'); }}>
              <Trans>添加更多</Trans>
            </Button>
            <Button size="sm" variant="ghost" disabled={importing} onClick={() => { void choose('replace'); }}>
              <Trans>重新选择</Trans>
            </Button>
          </div>
        ) : null}
        {pickerError === null ? null : <Alert variant="danger" action={{ label: <Trans>选择文件</Trans>, onAction: () => { void choose('replace'); } }}>{pickerError}</Alert>}
        {result === null ? null : (
          <Alert variant="warning" action={{ label: <Trans>重新选择</Trans>, onAction: () => { void choose('replace'); } }}>
            <p><Trans>导入未全部完成，成功的文件已保留。</Trans></p>
            <ul className="mt-2 max-h-48 overflow-auto break-all">
              {/* oxlint-disable-next-line react/no-array-index-key -- error messages can repeat and never reorder */}
              {result.errors.map((message, index) => <li key={index}>{message}</li>)}
            </ul>
          </Alert>
        )}
        {error === null ? null : (
          <Alert variant="danger" action={{ label: <Trans>重试</Trans>, onAction: confirm, disabled: importing }}>{error}</Alert>
        )}
      </div>
    </Dialog>
  );
}
