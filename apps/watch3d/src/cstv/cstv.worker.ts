import {
  BroadcastFetchError, HttpBroadcastReader, createDefaultFetcher, type BroadcastFetcher,
} from 'cs2parser/browser';
import type { SandboxFrame } from '../types/sandbox';
import { createFrameReader } from './decodeFrames';

type WorkerCommand =
  | { type: 'connect'; sessionId: number; url: string; useBridge: boolean }
  | { type: 'demo'; sessionId: number; file: File }
  | { type: 'resume'; sessionId: number; playhead: number }
  | { type: 'dispose'; sessionId: number }
  | { type: 'fetchResult'; requestId: number; ok: boolean; status?: number; text?: string; buffer?: ArrayBuffer; error?: string };

type WorkerEvent =
  | { type: 'ready'; sessionId: number }
  | { type: 'frames'; sessionId: number; frames: SandboxFrame[] }
  | { type: 'ended'; sessionId: number; error?: string }
  | { type: 'error'; sessionId: number; error: string }
  | { type: 'fetch'; requestId: number; url: string; binary: boolean };

const post = (msg: WorkerEvent) => self.postMessage(msg);

let activeSession = 0;
let activeParser: ReturnType<typeof createFrameReader> | undefined;
let live = false;
let playhead = 0;
let nextRequestId = 1;
const pendingFetches = new Map<number, { resolve: (val: unknown) => void; reject: (err: unknown) => void }>();

function cancelActive() {
  const parser = activeParser;
  activeParser = undefined;
  if (parser && !parser.hasEnded) {
    try {
      parser.cancel();
    } catch {
      // Parser already ended/cancelled.
    }
  }
}

function makeFetcher(input: string, useBridge: boolean): BroadcastFetcher {
  const base = new URL(input.trim());
  if (!['http:', 'https:'].includes(base.protocol)) throw new Error('Invalid CSTV URL');
  if (!base.pathname.endsWith('/')) base.pathname += '/';
  const resolveUrl = (path: string) => {
    const target = new URL(path.replace(/^\/+/, ''), base);
    if (target.origin !== base.origin) throw new Error('Invalid CSTV fragment URL');
    target.search = base.search;
    return target.href;
  };

  if (!useBridge) {
    const native = createDefaultFetcher(base.origin);
    return {
      json: (path, signal) => native.json(resolveUrl(path), signal),
      bytes: (path, signal) => native.bytes(resolveUrl(path), signal),
    };
  }

  function bridgeFetch(path: string, signal: AbortSignal | undefined, binary: boolean): Promise<unknown> {
    signal?.throwIfAborted();
    const requestId = nextRequestId++;
    return new Promise((resolve, reject) => {
      const onAbort = () => {
        pendingFetches.delete(requestId);
        reject(signal?.reason ?? new DOMException('Aborted', 'AbortError'));
      };
      signal?.addEventListener('abort', onAbort, { once: true });
      pendingFetches.set(requestId, {
        resolve: (value) => {
          signal?.removeEventListener('abort', onAbort);
          resolve(value);
        },
        reject: (err) => {
          signal?.removeEventListener('abort', onAbort);
          reject(err);
        },
      });
      post({ type: 'fetch', requestId, url: resolveUrl(path), binary });
    });
  }

  return {
    async json<T>(path: string, signal?: AbortSignal) {
      const text = await bridgeFetch(path, signal, false) as string;
      return JSON.parse(text) as T;
    },
    async bytes(path, signal) {
      try {
        const buffer = await bridgeFetch(path, signal, true) as ArrayBuffer;
        return { ok: true, data: new Uint8Array(buffer) };
      } catch (error) {
        if (error instanceof BroadcastFetchError && [404, 405].includes(error.status)) {
          return { ok: false, status: error.status };
        }
        throw error;
      }
    },
  };
}

function createBatchEmitter(sessionId: number, onFrame?: (frame: SandboxFrame) => void) {
  let batch: SandboxFrame[] = [];
  let timer: ReturnType<typeof setTimeout> | undefined;

  const flush = () => {
    if (timer !== undefined) {
      clearTimeout(timer);
      timer = undefined;
    }
    if (!batch.length || sessionId !== activeSession) {
      batch = [];
      return;
    }
    const out = batch;
    batch = [];
    post({ type: 'frames', sessionId, frames: out });
  };

  const push = (frame: SandboxFrame) => {
    if (sessionId !== activeSession) return;
    onFrame?.(frame);
    batch.push(frame);
    if (batch.length >= 24) {
      flush();
    } else if (timer === undefined) {
      timer = setTimeout(flush, 32);
    }
  };

  return { push, flush };
}

self.onmessage = async (event: MessageEvent<WorkerCommand>) => {
  const msg = event.data;

  if (msg.type === 'fetchResult') {
    const pending = pendingFetches.get(msg.requestId);
    if (!pending) return;
    pendingFetches.delete(msg.requestId);
    if (msg.ok) {
      pending.resolve(msg.buffer ?? msg.text ?? '');
    } else if (msg.status) {
      pending.reject(new BroadcastFetchError(msg.error || `HTTP ${msg.status}`, msg.status, ''));
    } else {
      pending.reject(new Error(msg.error || 'Bridge fetch failed'));
    }
    return;
  }

  if (msg.type === 'dispose') {
    if (msg.sessionId === activeSession) {
      activeSession++;
      cancelActive();
    }
    return;
  }

  if (msg.type === 'resume') {
    if (msg.sessionId === activeSession && !live) {
      playhead = msg.playhead;
      if (activeParser?.isPaused) activeParser.resume();
    }
    return;
  }

  if (msg.type === 'connect') {
    cancelActive();
    activeSession = msg.sessionId;
    live = true;
    const emitter = createBatchEmitter(msg.sessionId);
    const parser = createFrameReader(emitter.push);
    activeParser = parser;
    try {
      const reader = new HttpBroadcastReader(parser, msg.url, {
        fetcher: makeFetcher(msg.url, msg.useBridge),
      });
      const result = await reader.start();
      if (activeSession !== msg.sessionId || activeParser !== parser) return;
      if (result.status !== 'ready') {
        throw new Error(`CSTV: ${result.status}`);
      }
      post({ type: 'ready', sessionId: msg.sessionId });
      void reader.run().then(
        (outcome) => {
          emitter.flush();
          if (activeSession !== msg.sessionId || activeParser !== parser) return;
          post({
            type: 'ended',
            sessionId: msg.sessionId,
            error: outcome.status === 'timeout' ? 'CSTV relay timed out' : undefined,
          });
        },
        (error) => {
          emitter.flush();
          if (activeSession !== msg.sessionId || activeParser !== parser) return;
          post({
            type: 'ended',
            sessionId: msg.sessionId,
            error: error instanceof Error ? error.message : String(error),
          });
        },
      );
    } catch (error) {
      emitter.flush();
      if (activeSession === msg.sessionId) {
        post({
          type: 'error',
          sessionId: msg.sessionId,
          error: error instanceof Error ? error.message : String(error),
        });
      }
    }
    return;
  }

  if (msg.type === 'demo') {
    cancelActive();
    activeSession = msg.sessionId;
    live = false;
    playhead = 0;
    let firstFrame = false;
    let parserRef: ReturnType<typeof createFrameReader> | undefined;
    const emitter = createBatchEmitter(msg.sessionId, (frame) => {
      if (!firstFrame) {
        firstFrame = true;
        playhead = frame.matchTimeSec;
        post({ type: 'ready', sessionId: msg.sessionId });
      }
      if (frame.matchTimeSec >= playhead + 12) {
        void parserRef?.pause().catch(() => {});
      }
    });
    const parser = createFrameReader(emitter.push);
    parserRef = parser;
    activeParser = parser;
    try {
      const outcome = await parser.parseDemo(msg.file);
      emitter.flush();
      if (activeSession !== msg.sessionId || activeParser !== parser) return;
      if (outcome.status !== 'complete' || !firstFrame) {
        const err = `Demo: ${firstFrame ? outcome.status : 'no frames'}`;
        post(firstFrame
          ? { type: 'ended', sessionId: msg.sessionId, error: err }
          : { type: 'error', sessionId: msg.sessionId, error: err });
        return;
      }
      post({ type: 'ended', sessionId: msg.sessionId });
    } catch (error) {
      emitter.flush();
      if (activeSession !== msg.sessionId || activeParser !== parser) return;
      const err = error instanceof Error ? error.message : String(error);
      post(firstFrame
        ? { type: 'ended', sessionId: msg.sessionId, error: err }
        : { type: 'error', sessionId: msg.sessionId, error: err });
    }
  }
};
