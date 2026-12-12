import mpegts from 'mpegts.js';
import { LoadStats, type Loader, type LoaderCallbacks, type LoaderConfiguration, type LoaderContext } from 'hls.js';
import type { BridgeStreamHandle, Watch3DBridge } from '../types/bridge';

type Headers = Record<string, string>;

export function flvLoader(bridge: Watch3DBridge, headers?: Headers) {
  return class BridgeLoader extends mpegts.BaseLoader {
    private stream?: BridgeStreamHandle;

    constructor() { super('watch3d-flv'); }

    open(source: mpegts.MediaSegment, range: mpegts.Range) {
      this.abort();
      this._status = mpegts.LoaderStatus.kConnecting;
      let received = 0;
      const request = { ...headers };
      if (range.from || range.to >= 0) request.Range = `bytes=${range.from}-${range.to < 0 ? '' : range.to}`;
      this.stream = bridge.openStream(source.url, request, {
        onChunk: bytes => {
          if (!this.isWorking()) return;
          this._status = mpegts.LoaderStatus.kBuffering;
          const start = range.from + received;
          received += bytes.byteLength;
          this.onDataArrival(bytes.slice().buffer, start, received);
        },
        onDone: () => {
          if (!this.isWorking()) return;
          this._status = mpegts.LoaderStatus.kComplete;
          this.onComplete(range.from, range.from + received - 1);
        },
        onError: error => {
          if (!this.isWorking()) return;
          this._status = mpegts.LoaderStatus.kError;
          // 1.8.2 declares the whole constants object here but passes its string member.
          this.onError(mpegts.LoaderErrors.EXCEPTION as unknown as mpegts.LoaderErrors,
            { code: -1, msg: error.message });
        },
      });
    }

    abort() {
      this._status = mpegts.LoaderStatus.kIdle;
      this.stream?.abort();
      this.stream = undefined;
    }

    destroy() { this.abort(); super.destroy(); }
  };
}

export function hlsLoader(bridge: Watch3DBridge, headers?: Headers) {
  return class BridgeLoader<T extends LoaderContext> implements Loader<T> {
    context: T | null = null;
    stats = new LoadStats();
    private timer?: number;
    private callbacks?: LoaderCallbacks<T>;

    load(context: T, config: LoaderConfiguration, callbacks: LoaderCallbacks<T>) {
      this.context = context;
      this.callbacks = callbacks;
      const { stats } = this;
      stats.loading.start = performance.now();
      const request = { ...headers, ...context.headers };
      if (context.rangeEnd) request.Range = `bytes=${context.rangeStart ?? 0}-${context.rangeEnd - 1}`;
      const timeout = config.loadPolicy.maxLoadTimeMs;
      if (Number.isFinite(timeout)) {
        this.timer = window.setTimeout(() => {
          this.callbacks = undefined;
          callbacks.onTimeout(stats, context, null);
        }, timeout);
      }
      const data = context.responseType === 'arraybuffer'
        ? bridge.fetchBinary(context.url, request) : bridge.fetchText(context.url, request);
      void data.then(payload => {
        if (!this.callbacks) return;
        clearTimeout(this.timer);
        this.callbacks = undefined;
        stats.loading.first = stats.loading.end = performance.now();
        stats.loaded = stats.total = typeof payload === 'string' ? payload.length : payload.byteLength;
        stats.bwEstimate = stats.total * 8000 / Math.max(1, stats.loading.end - stats.loading.start);
        callbacks.onProgress?.(stats, context, payload, null);
        callbacks.onSuccess({ url: context.url, data: payload, code: 200 }, stats, context, null);
      }, error => {
        if (!this.callbacks) return;
        clearTimeout(this.timer);
        this.callbacks = undefined;
        callbacks.onError({ code: error.status ?? 0, text: error.message }, context, null, stats);
      });
    }

    abort() {
      const callbacks = this.callbacks;
      this.destroy();
      if (callbacks && this.context) {
        this.stats.aborted = true;
        callbacks.onAbort?.(this.stats, this.context, null);
      }
    }

    destroy() {
      clearTimeout(this.timer);
      this.callbacks = undefined;
    }
  };
}
