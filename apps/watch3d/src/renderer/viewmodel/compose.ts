import type { AssetSource } from './sourceAssets.ts';

interface CompositorExports extends WebAssembly.Exports {
  memory: WebAssembly.Memory;
  request_ptr(): number;
  result_ptr(): number;
  render(length: number): number;
  release(): void;
}

const decode = new TextDecoder('utf-8', { fatal: true });
const encode = new TextEncoder();

export function createRenderer(module: WebAssembly.Module, source: AssetSource) {
  let staged: Uint8Array | undefined;
  let failed: unknown;
  function read(ptr: number, length: number, out: number, capacity: number): number {
    if (!out) {
      const path = decode.decode(new Uint8Array(api.memory.buffer, ptr, length));
      try {
        staged = source.read(path);
        return staged?.length ?? 0;
      } catch (error) {
        failed ??= error;
        return -1;
      }
    }
    // Allocating the destination in Rust may have detached the old view.
    if (!staged || capacity !== staged.length) return -1;
    new Uint8Array(api.memory.buffer, out, capacity).set(staged);
    staged = undefined;
    return capacity;
  }
  const instance = new WebAssembly.Instance(module, { assets: { read } });
  const api = instance.exports as CompositorExports;
  return (body: string) => {
    const request = encode.encode(body);
    if (!request.length || request.length > 4096) throw Error('Invalid appearance request size');
    const start = api.request_ptr();
    new Uint8Array(api.memory.buffer, start, request.length).set(request);
    failed = undefined;
    try {
      const length = api.render(request.length);
      // A missing optional attachment can still leave a valid weapon.
      if (length < 0 && failed) throw failed;
      if (!length || Math.abs(length) > 192 * 1024 * 1024) throw Error('Invalid appearance size');
      const ptr = api.result_ptr();
      const bytes = new Uint8Array(api.memory.buffer, ptr, Math.abs(length));
      if (length < 0) throw Error(decode.decode(bytes));
      return bytes.slice().buffer;
    } finally {
      staged = undefined;
      api.release();
    }
  };
}
