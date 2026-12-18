import { invoke } from '@tauri-apps/api/core';

import { t } from '@lingui/core/macro';

export class DesktopError extends Error {
  readonly status: number;
  readonly code: string | undefined;

  constructor(message: string, status: number, code?: string) {
    super(message);
    this.name = 'DesktopError';
    this.status = status;
    this.code = code;
  }
}

export type RequestOptions = Omit<RequestInit, 'body' | 'signal' | 'headers'> & {
  body?: unknown;
  /** Null keeps a state-changing native invocation attached until it settles. */
  timeoutMs?: number | null;
  signal?: AbortSignal | undefined;
};

// A cache miss can run the demo worker (12 min limit), followed by indexing
// and encoding. A closed viewport can still cancel its wait via AbortSignal.
export const REPLAY_PREPARATION_TIMEOUT_MS = 15 * 60_000;

const RESOURCE_PREFIX = '/api';

/** Build a URL owned by the desktop media protocol without accepting an arbitrary origin. */
export function desktopMediaUrl(path: string): string {
  if (path.startsWith(`${RESOURCE_PREFIX}/`)) {
    const managedPath = path.slice(RESOURCE_PREFIX.length);
    const origin = typeof navigator !== 'undefined' && /Windows/i.test(navigator.userAgent)
      ? 'http://vibe-cs-media.localhost'
      : 'vibe-cs-media://localhost';
    return `${origin}${managedPath}`;
  }
  throw new DesktopError(t`媒体地址不是本地服务路径。`, 0, 'INVALID_MEDIA_URL');
}

export async function request<T>(path: string, options: RequestOptions = {}): Promise<T> {
  const {
    body: requestBody,
    timeoutMs = 15_000,
    signal: callerSignal,
    method = 'GET',
  } = options;
  if (callerSignal?.aborted) {
    throw new DesktopError(t`请求超时或已取消，请稍后重试。`, 0, 'REQUEST_ABORTED');
  }
  if (requestBody instanceof FormData) {
    throw new DesktopError(t`无法连接到本地服务，请确认服务正在运行。`, 0, 'NATIVE_UPLOAD_REQUIRED');
  }
  const controller = new AbortController();
  const timer = timeoutMs === null
    ? null
    : globalThis.setTimeout(() => controller.abort(), timeoutMs);

  const abortFromCaller = () => controller.abort();
  callerSignal?.addEventListener('abort', abortFromCaller, { once: true });

  try {
    const invocation = invoke<T>('desktop_call', {
      call: {
        method: method.toLocaleLowerCase(),
        path,
        ...(requestBody === undefined ? {} : { body: requestBody }),
      },
    });
    const cancellation = new Promise<never>((_resolve, reject) => {
      controller.signal.addEventListener('abort', () => {
        reject(new DesktopError(t`请求超时或已取消，请稍后重试。`, 0, 'REQUEST_ABORTED'));
      }, { once: true });
    });
    return await Promise.race([invocation, cancellation]);
  } catch (error) {
    if (error instanceof DesktopError) throw error;
    if (isDesktopCommandFailure(error)) throw commandFailure(error);
    throw new DesktopError(t`无法连接到本地服务，请确认服务正在运行。`, 0, 'DESKTOP_COMMAND_FAILED');
  } finally {
    if (timer !== null) globalThis.clearTimeout(timer);
    callerSignal?.removeEventListener('abort', abortFromCaller);
  }
}

export async function requestBinary(
  path: string,
  signal?: AbortSignal,
  { timeoutMs = 60_000, maximumMebibytes = 128 } = {},
): Promise<ArrayBuffer> {
  if (signal?.aborted) throw new DesktopError(t`请求超时或已取消，请稍后重试。`, 0, 'REQUEST_ABORTED');
  const controller = new AbortController();
  const timer = globalThis.setTimeout(() => controller.abort(), timeoutMs);
  const abortFromCaller = () => controller.abort();
  signal?.addEventListener('abort', abortFromCaller, { once: true });
  try {
    const invocation = invoke<ArrayBuffer>('desktop_binary', { path });
    const cancellation = new Promise<never>((_resolve, reject) => {
      controller.signal.addEventListener('abort', () => {
        reject(new DesktopError(t`请求超时或已取消，请稍后重试。`, 0, 'REQUEST_ABORTED'));
      }, { once: true });
    });
    const buffer = await Promise.race([invocation, cancellation]);
    if (buffer.byteLength > maximumMebibytes * 1024 * 1024) throw new DesktopError(t`二进制数据超过 ${maximumMebibytes} MiB 上限。`, 413, 'BINARY_TOO_LARGE');
    return buffer;
  } catch (error) {
    if (error instanceof DesktopError) throw error;
    if (isDesktopCommandFailure(error)) throw commandFailure(error);
    throw new DesktopError(t`无法连接到本地服务，请确认服务正在运行。`, 0, 'DESKTOP_COMMAND_FAILED');
  } finally {
    globalThis.clearTimeout(timer);
    signal?.removeEventListener('abort', abortFromCaller);
  }
}

export interface DesktopCommandFailure {
  status: number;
  code: string;
  message: string;
}

export function isDesktopCommandFailure(value: unknown): value is DesktopCommandFailure {
  if (!value || typeof value !== 'object') return false;
  const candidate = value as Partial<DesktopCommandFailure>;
  return typeof candidate.status === 'number'
    && typeof candidate.code === 'string'
    && typeof candidate.message === 'string';
}

/**
 * The service's failure, as a `DesktopError` a Notice can print.
 */
export function commandFailure(failure: DesktopCommandFailure): DesktopError {
  const message = failure.code === 'storage_error'
    ? t`本地数据库读写失败`
    : failure.code === 'filesystem_error'
      ? t`本地文件读写失败`
      : failure.message;
  return new DesktopError(message, failure.status, failure.code);
}

function utf8Hex(value: string): string {
  return Array.from(new TextEncoder().encode(value), (byte) => byte.toString(16).padStart(2, '0')).join('');
}

export async function uploadNativeFile<T>(path: string, file: File, projectId?: string): Promise<T> {
  try {
    return await invoke<T>(
      'desktop_upload',
      await file.arrayBuffer(),
      {
        headers: {
          'x-vibe-upload-path': path,
          'x-vibe-filename-hex': utf8Hex(file.name),
          ...(projectId ? { 'x-vibe-project-id': projectId } : {}),
        },
      },
    );
  } catch (error) {
    if (isDesktopCommandFailure(error)) throw commandFailure(error);
    throw new DesktopError(t`无法连接到本地服务，请确认服务正在运行。`, 0, 'DESKTOP_UPLOAD_FAILED');
  }
}

export function queryString(values: Record<string, string | number | boolean | undefined>): string {
  const params = new URLSearchParams();
  Object.entries(values).forEach(([key, value]) => {
    if (value !== undefined && value !== '') params.set(key, String(value));
  });
  const result = params.toString();
  return result ? `?${result}` : '';
}

export function readableError(error: unknown): string {
  if (error instanceof DesktopError) return error.message;
  return t`发生未知错误，请重试。`;
}
