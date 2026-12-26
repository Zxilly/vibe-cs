// At most one large mesh may be in flight. A POV switch drops stale jobs
// before they reach the worker, without discarding its parsed item schema.
export class Compositor {
  private readonly worker: Worker;
  private stopped?: Error;
  private reject?: (error: Error) => void;
  private tail: Promise<unknown>;
  get closed() { return !!this.stopped; }
  readonly ready: Promise<void>;

  constructor(files?: File[]) {
    this.worker = new Worker(new URL('./compositor.worker.ts', import.meta.url), { type: 'module' });
    this.worker.onerror = e => this.dispose(Error(e.message || 'Equipment worker failed'));
    this.worker.onmessageerror = () => this.dispose(Error('Invalid equipment worker response'));
    this.ready = this.send({ files }).then(() => undefined);
    this.tail = this.ready;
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

  render(body: string, signal: AbortSignal) {
    const task = this.tail.then(async () => {
      signal.throwIfAborted();
      const bytes = await this.send(body);
      signal.throwIfAborted();
      return bytes;
    });
    this.tail = task.catch(() => {});
    return task;
  }

  dispose(error = Error('Equipment worker closed')) {
    this.stopped = error;
    this.worker.terminate();
    this.reject?.(error);
  }
}
