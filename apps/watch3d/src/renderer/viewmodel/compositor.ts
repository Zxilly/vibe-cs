// At most one large mesh may be in flight. POV jobs jump ahead of background
// third-person jobs, and a POV switch drops stale jobs before they reach the
// worker without discarding its parsed item schema.
interface QueuedJob {
  body: string;
  signal: AbortSignal;
  priority: number;
  resolve(buffer: ArrayBuffer): void;
  reject(error: unknown): void;
}

export class Compositor {
  private readonly worker: Worker;
  private stopped?: Error;
  private reject?: (error: Error) => void;
  private readonly queue: QueuedJob[] = [];
  private busy = false;
  get closed() { return !!this.stopped; }
  readonly ready: Promise<void>;

  constructor(files?: File[]) {
    this.worker = new Worker(new URL('./compositor.worker.ts', import.meta.url), { type: 'module' });
    this.worker.onerror = e => this.dispose(Error(e.message || 'Equipment worker failed'));
    this.worker.onmessageerror = () => this.dispose(Error('Invalid equipment worker response'));
    this.busy = true;
    this.ready = this.send({ files }).then(() => {
      this.busy = false;
      this.drain();
    });
  }

  private async send(data: { files?: File[] } | string) {
    if (this.stopped) throw this.stopped;
    const timer = setTimeout(() => this.dispose(Error('Equipment worker timed out')), 90_000);
    try {
      const reply = new Promise<ArrayBuffer>((resolve, reject) => {
        this.reject = reject;
        this.worker.onmessage = ({ data }) => {
          if (data.fatal) this.dispose(Error(data.error));
          else if (data.error) reject(Error(data.error));
          else resolve(data.buffer);
        };
      });
      this.worker.postMessage(data);
      return await reply;
    } finally {
      clearTimeout(timer);
      this.worker.onmessage = null;
      this.reject = undefined;
    }
  }

  private drain() {
    if (this.busy || this.stopped) return;
    while (this.queue.length) {
      const next = this.queue.shift()!;
      if (next.signal.aborted) {
        next.reject(next.signal.reason ?? new DOMException('Aborted', 'AbortError'));
        continue;
      }
      this.busy = true;
      void this.send(next.body).then(
        bytes => {
          if (next.signal.aborted) next.reject(next.signal.reason ?? new DOMException('Aborted', 'AbortError'));
          else next.resolve(bytes);
        },
        error => next.reject(error),
      ).finally(() => {
        this.busy = false;
        this.drain();
      });
      return;
    }
  }

  render(body: string, signal: AbortSignal, priority = 1) {
    if (this.stopped) return Promise.reject(this.stopped);
    if (signal.aborted) return Promise.reject(signal.reason ?? new DOMException('Aborted', 'AbortError'));
    return new Promise<ArrayBuffer>((resolve, reject) => {
      const job: QueuedJob = { body, signal, priority, resolve, reject };
      // Higher priority runs first; equal priority stays FIFO.
      let idx = this.queue.length;
      while (idx > 0 && this.queue[idx - 1].priority < priority) idx--;
      this.queue.splice(idx, 0, job);
      this.drain();
    });
  }

  dispose(error = Error('Equipment worker closed')) {
    this.stopped = error;
    this.worker.terminate();
    this.reject?.(error);
    while (this.queue.length) this.queue.shift()!.reject(error);
  }
}
