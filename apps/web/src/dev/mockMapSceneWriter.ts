/** The VMSC container around a synthetic manifest: header, padded JSON, then the 4-byte aligned binary section. */
import { crc32 } from '../data/compressedBinary';

/** The format this mock writes; VERSION of data/mapSceneBinary.ts. */
const VERSION = 8;

export interface VmscWriter {
  /** Appends a view's bytes on a 4-byte boundary and returns its offset. */
  readonly append: (data: Uint8Array | Uint16Array) => number;
  /** The whole file, around the manifest that lists every appended view. */
  readonly finish: (manifest: object) => ArrayBuffer;
}

export function createVmscWriter(): VmscWriter {
  const parts: Uint8Array[] = [];
  let length = 0;
  return {
    append: (data) => {
      const offset = length;
      const bytes = new Uint8Array((data.byteLength + 3) & ~3);
      bytes.set(new Uint8Array(data.buffer, data.byteOffset, data.byteLength));
      parts.push(bytes);
      length += bytes.length;
      return offset;
    },
    finish: (manifest) => {
      const encoder = new TextEncoder();
      let json = JSON.stringify(manifest);
      json += ' '.repeat((4 - (encoder.encode(json).length % 4)) % 4);
      const text = encoder.encode(json);

      const output = new Uint8Array(16 + text.length + length);
      output.set(encoder.encode('VMSC'));
      output.set(text, 16);
      let offset = 16 + text.length;
      for (const part of parts) { output.set(part, offset); offset += part.length; }
      const header = new DataView(output.buffer);
      header.setUint32(4, VERSION, true);
      header.setUint32(8, text.length, true);
      header.setUint32(12, crc32(output.subarray(16)), true);
      return output.buffer;
    },
  };
}
