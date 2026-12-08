/** Prepare FFmpeg SDK, bundled HLAE, and demo-worker sidecar, then launch Tauri dev or build. */
import process from 'node:process';
import { bootstrapFfmpegSdk } from './bootstrap-ffmpeg-sdk.mjs';
import { bootstrapHlae } from './bootstrap-hlae.mjs';
import { bootstrapUpscalers } from './bootstrap-upscalers.mjs';
import { buildDemoWorkerSidecar } from './build-demo-worker-sidecar.mjs';
import { runPnpm } from './rust-env.mjs';

const mode = process.argv[2];
if (mode !== 'dev' && mode !== 'build') {
  throw new Error('Usage: node scripts/desktop.mjs <dev|build> [extra args...]');
}

bootstrapFfmpegSdk();
bootstrapHlae();
bootstrapUpscalers();
buildDemoWorkerSidecar();
runPnpm(['--filter', '@vibe-cs/desktop', mode, ...process.argv.slice(3)]);
