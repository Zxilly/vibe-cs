import { getWatch3DBridge } from '../types/bridge.ts';
import type { SandboxFrame } from '../types/sandbox';
import { FrameTimeline } from './FrameTimeline.ts';
import type { DemoRound } from './demoRounds';

export interface DemoIndex {
  rounds: DemoRound[];
  packets: Record<number, number>;
}

type WorkerEvent =
  | { type: 'ready'; sessionId: number; durationSec?: number }
  | { type: 'frames'; sessionId: number; frames: SandboxFrame[] }
  | { type: 'ended'; sessionId: number; error?: string }
  | { type: 'error'; sessionId: number; error: string }
  | { type: 'fetch'; requestId: number; url: string; binary: boolean };

export class CstvSession {
  readonly timeline = new FrameTimeline();
  live = false;
  ended = false;
  durationSec?: number;
  index?: DemoIndex;
  private indexing?: Worker;
  private sessionId = 0;
  private worker?: Worker;
  private readyResolve?: () => void;
  private readyReject?: (error: Error) => void;
  private readonly report: (error?: unknown) => void;

  constructor(report: (error?: unknown) => void = () => {}) {
    this.report = report;
  }

  private ensureWorker(): Worker {
    if (this.worker) return this.worker;
    const worker = new Worker(new URL('./cstv.worker.ts', import.meta.url), { type: 'module' });
    worker.onmessage = (event: MessageEvent<WorkerEvent>) => {
      const msg = event.data;
      if (msg.type === 'fetch') {
        void this.handleBridgeFetch(worker, msg.requestId, msg.url, msg.binary);
        return;
      }
      if (msg.sessionId !== this.sessionId) return;
      if (msg.type === 'frames') {
        for (const frame of msg.frames) this.timeline.push(frame);
        return;
      }
      if (msg.type === 'ready') {
        this.durationSec = msg.durationSec;
        const resolve = this.readyResolve;
        this.readyResolve = undefined;
        this.readyReject = undefined;
        resolve?.();
        return;
      }
      if (msg.type === 'error') {
        this.ended = true;
        const reject = this.readyReject;
        this.readyResolve = undefined;
        this.readyReject = undefined;
        if (reject) reject(new Error(msg.error));
        else this.report(new Error(msg.error));
        return;
      }
      if (msg.type === 'ended') {
        this.ended = true;
        this.report(msg.error ? new Error(msg.error) : undefined);
      }
    };
    worker.onerror = (event) => {
      this.ended = true;
      const err = new Error(event.message || 'CSTV worker error');
      const reject = this.readyReject;
      this.readyResolve = undefined;
      this.readyReject = undefined;
      if (reject) reject(err);
      else this.report(err);
    };
    this.worker = worker;
    return worker;
  }

  private async handleBridgeFetch(worker: Worker, requestId: number, url: string, binary: boolean) {
    const bridge = getWatch3DBridge();
    if (!bridge) {
      worker.postMessage({ type: 'fetchResult', requestId, ok: false, error: 'Watch3D Bridge is not installed' });
      return;
    }
    try {
      if (binary) {
        const buffer = await bridge.fetchBinary(url);
        worker.postMessage({ type: 'fetchResult', requestId, ok: true, buffer }, [buffer]);
      } else {
        const text = await bridge.fetchText(url);
        worker.postMessage({ type: 'fetchResult', requestId, ok: true, text });
      }
    } catch (cause) {
      const status = (cause as { status?: number })?.status;
      const error = cause instanceof Error ? cause.message : String(cause);
      worker.postMessage({ type: 'fetchResult', requestId, ok: false, status, error });
    }
  }

  connect(url: string): Promise<void> {
    const id = this.reset();
    this.live = true;
    const worker = this.ensureWorker();
    const useBridge = Boolean(getWatch3DBridge());
    return new Promise((resolve, reject) => {
      this.readyResolve = resolve;
      this.readyReject = reject;
      worker.postMessage({ type: 'connect', sessionId: id, url, useBridge });
    });
  }

  loadLocalDemo(file: File, targetSec?: number): Promise<void> {
    // A new target supersedes any in-flight FullPacket scan.
    if (targetSec !== undefined || this.ended) {
      this.worker?.terminate();
      this.worker = undefined;
    }
    const id = this.reset(targetSec !== undefined);
    if (targetSec === undefined) {
      // The rules-only scan never constructs player frames. It can finish
      // independently while playback decodes the opening round.
      const scan = new Worker(new URL('./cstv.worker.ts', import.meta.url), { type: 'module' });
      this.indexing = scan;
      const finish = (index?: DemoIndex) => {
        scan.terminate();
        if (this.indexing !== scan) return;
        this.indexing = undefined;
        this.index = index;
      };
      scan.onmessage = (event: MessageEvent<DemoIndex>) => finish(event.data);
      scan.onerror = () => finish();
      scan.postMessage({ type: 'index', file });
    }
    const worker = this.ensureWorker();
    return new Promise((resolve, reject) => {
      this.readyResolve = resolve;
      this.readyReject = reject;
      worker.postMessage({ type: 'demo', sessionId: id, file, targetSec: targetSec ?? 0, packets: this.index?.packets });
    });
  }

  advance(time: number) {
    if (!this.live && !this.ended && this.worker && (this.timeline.last?.matchTimeSec ?? 0) < time + 18) {
      this.worker.postMessage({ type: 'resume', sessionId: this.sessionId, playhead: time });
    }
  }

  private reset(keepIndex = false) {
    if (!keepIndex) {
      this.indexing?.terminate();
      this.indexing = undefined;
      this.index = undefined;
    }
    if (this.worker) {
      this.worker.postMessage({ type: 'dispose', sessionId: this.sessionId });
    }
    this.readyReject?.(new DOMException('CSTV session cancelled', 'AbortError'));
    this.readyResolve = undefined;
    this.readyReject = undefined;
    this.live = false;
    this.durationSec = undefined;
    this.ended = false;
    this.timeline.clear();
    return ++this.sessionId;
  }

  dispose() {
    this.worker?.terminate();
    this.worker = undefined;
    this.reset();
  }
}
