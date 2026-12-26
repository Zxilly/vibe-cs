export interface DouyuResolveOptions {
  /** Preferred quality rate index (0 = highest/source). */
  rate?: number;
  /** Preferred CDN key (e.g. 'ws-h5', 'tct-h5', 'ali-h5'). */
  cdn?: string;
  /** Abort signal if supported by the caller. */
  signal?: AbortSignal;
}

export interface DouyuStreamResult {
  roomId: string;
  title?: string;
  isLive: boolean;
  flvUrl?: string;
  hlsUrl?: string;
  cdn?: string;
  rate?: number;
  headers?: Record<string, string>;
}

export interface BridgeStreamCallbacks {
  onHeaders?: (status: number, headers: Record<string, string>) => void;
  onChunk: (chunk: Uint8Array) => void;
  onDone?: () => void;
  onError?: (error: Error) => void;
}

export interface BridgeStreamHandle {
  abort: () => void;
}

export interface Watch3DBridge {
  readonly version: string;
  resolveDouyuStream(
    roomId: string,
    opts?: DouyuResolveOptions,
  ): Promise<DouyuStreamResult>;
  fetchBinary(
    url: string,
    headers?: Record<string, string>,
  ): Promise<ArrayBuffer>;
  fetchText(
    url: string,
    headers?: Record<string, string>,
  ): Promise<string>;
  openStream(
    url: string,
    headers: Record<string, string> | undefined,
    callbacks: BridgeStreamCallbacks,
  ): BridgeStreamHandle;
}

declare global {
  interface Window {
    __CS_WATCH3D_BRIDGE__?: Watch3DBridge;
  }
}

export const BRIDGE_LATEST_VERSION = '0.4.0';

// EdgeOne ships the built userscript with the app. Only maps are deployed separately.
export const BRIDGE_USERSCRIPT_PATH = `/watch3d-bridge.user.js?v=${BRIDGE_LATEST_VERSION}`;

export function getWatch3DBridge(): Watch3DBridge | null {
  if (typeof window === 'undefined') {
    return null;
  }
  return window.__CS_WATCH3D_BRIDGE__ ?? null;
}
