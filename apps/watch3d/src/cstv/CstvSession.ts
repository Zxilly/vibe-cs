import {
  BroadcastFetchError, HttpBroadcastReader, createDefaultFetcher, type BroadcastFetcher,
} from 'cs2parser/browser';
import { getWatch3DBridge } from '../types/bridge';
import { FrameTimeline } from './FrameTimeline';
import { createFrameReader } from './decodeFrames';

export function broadcastFetcher(input: string): BroadcastFetcher {
  const base = new URL(input.trim());
  if (!['http:', 'https:'].includes(base.protocol)) throw new Error('Invalid CSTV URL');
  if (!base.pathname.endsWith('/')) base.pathname += '/';
  const url = (path: string) => {
    const target = new URL(path.replace(/^\/+/, ''), base);
    if (target.origin !== base.origin) throw new Error('Invalid CSTV fragment URL');
    target.search = base.search;
    return target.href;
  };
  const native = createDefaultFetcher(base.origin);
  const bridge = getWatch3DBridge();
  if (!bridge) return {
    json: (path, signal) => native.json(url(path), signal),
    bytes: (path, signal) => native.bytes(url(path), signal),
  };
  async function read(path: string, signal: AbortSignal | undefined, binary: boolean) {
    signal?.throwIfAborted();
    try {
      const data = await (binary ? bridge!.fetchBinary(url(path)) : bridge!.fetchText(url(path)));
      signal?.throwIfAborted();
      return data;
    } catch (cause) {
      const status = (cause as { status?: number })?.status;
      if (status) throw new BroadcastFetchError(`HTTP ${status} for ${path}`, status, path);
      throw cause;
    }
  }
  return {
    async json<T>(path: string, signal?: AbortSignal) {
      return JSON.parse(await read(path, signal, false) as string) as T;
    },
    async bytes(path, signal) {
      try {
        return { ok: true, data: new Uint8Array(await read(path, signal, true) as ArrayBuffer) };
      } catch (error) {
        if (error instanceof BroadcastFetchError && [404, 405].includes(error.status)) {
          return { ok: false, status: error.status };
        }
        throw error;
      }
    },
  };
}

export class CstvSession {
  readonly timeline = new FrameTimeline();
  live = false;
  ended = false;
  private playhead = 0;
  private parser?: ReturnType<typeof createFrameReader>;
  private readonly report: (error?: unknown) => void;

  constructor(report: (error?: unknown) => void = () => {}) { this.report = report; }

  async connect(url: string) {
    this.dispose();
    this.live = true;
    const parser = createFrameReader(frame => this.timeline.push(frame));
    this.parser = parser;
    const reader = new HttpBroadcastReader(parser, url, { fetcher: broadcastFetcher(url) });
    const result = await reader.start();
    if (this.parser !== parser) return;
    if (result.status !== 'ready') throw new Error(`CSTV: ${result.status}`);
    void reader.run().then(outcome => {
      if (this.parser !== parser) return;
      this.ended = true;
      this.report(outcome.status === 'timeout' ? new Error('CSTV relay timed out') : undefined);
    }, error => {
      if (this.parser === parser) { this.ended = true; this.report(error); }
    });
  }

  loadLocalDemo(file: File): Promise<void> {
    this.dispose();
    this.live = false;
    this.playhead = 0;
    return new Promise((resolve, reject) => {
      const parser = createFrameReader(frame => {
        if (this.parser !== parser) return;
        if (!this.timeline.length) {
          this.playhead = frame.matchTimeSec;
          resolve();
        }
        this.timeline.push(frame);
        // Backpressure at tick boundaries keeps a long demo's opening playable.
        if (frame.matchTimeSec >= this.playhead + 12) void parser.pause().catch(() => {});
      });
      this.parser = parser;
      const fail = (error: unknown) => {
        if (this.parser !== parser) return resolve();
        this.ended = true;
        if (this.timeline.length) this.report(error);
        else reject(error);
      };
      void parser.parseDemo(file).then(outcome => {
        if (this.parser !== parser) return resolve();
        if (outcome.status !== 'complete' || !this.timeline.length) {
          return fail(new Error(`Demo: ${this.timeline.length ? outcome.status : 'no frames'}`));
        }
        this.ended = true;
        this.report();
      }, fail);
    });
  }

  advance(time: number) {
    this.playhead = time;
    if (!this.live && this.parser?.isPaused && (this.timeline.last?.matchTimeSec ?? 0) < time + 5) {
      this.parser.resume();
    }
  }

  dispose() {
    const parser = this.parser;
    this.parser = undefined;
    if (parser && !parser.hasEnded) parser.cancel();
    this.timeline.clear();
    this.ended = false;
  }
}
