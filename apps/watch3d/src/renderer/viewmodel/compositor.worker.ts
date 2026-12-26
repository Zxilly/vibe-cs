import { base, compositorModule, equipmentCatalog } from './equipment.ts';
import { HostedSource } from './sourceAssets.ts';
import { createRenderer } from './compose.ts';
import { VpkSource } from './vpkSource.ts';

let render: ReturnType<typeof createRenderer> | undefined;

// Client serializes initialization and renders. A trap invalidates the Rust
// instance, whereas an unsupported cosmetic affects only this one request.
self.onmessage = async ({ data }: MessageEvent<{ files?: File[] } | string>) => {
  try {
    if (typeof data !== 'string') {
      const [module, source] = await Promise.all([
        compositorModule(),
        data.files ? new VpkSource(data.files) : equipmentCatalog('sources').then(index => new HostedSource(base, index)),
      ]);
      render = createRenderer(module, source);
      self.postMessage({ ready: true });
      return;
    }
    const buffer = render!(data);
    self.postMessage({ buffer }, { transfer: [buffer] });
  } catch (error) {
    self.postMessage({ error: String(error), fatal: !render || error instanceof WebAssembly.RuntimeError });
  }
};
