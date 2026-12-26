// Seeking scans thousands of small commands. Batch nearby reads into one
// File slice while keeping just one window in memory, even for multi-GB maps.
export function demoSource(file: Blob) {
  let start = 0;
  let bytes = new Uint8Array();
  return {
    size: file.size,
    async read(offset: number, length: number, signal?: AbortSignal) {
      signal?.throwIfAborted();
      if (offset < start || offset + length > start + bytes.byteLength) {
        const data = await file.slice(offset, offset + Math.max(length, 2 * 1024 * 1024)).arrayBuffer();
        signal?.throwIfAborted();
        start = offset;
        bytes = new Uint8Array(data);
      }
      return bytes.subarray(offset - start, offset - start + length);
    },
  };
}
