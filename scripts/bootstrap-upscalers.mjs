/** Download and install official AMD FidelityFX FSR 3.1 (v2.4.0) and NVIDIA DLSS (v310.9.16) Vulkan SDKs under .deps/. */
import fs from 'node:fs';
import path from 'node:path';
import process from 'node:process';
import { isMain, run, workspaceRoot } from './rust-env.mjs';

const dependencyRoot = path.join(workspaceRoot, '.deps');
const markerName = '.vibe-cs-sdk-version';

const FFX_TAG = 'v2.4.0';
const FFX_RAW = `https://raw.githubusercontent.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/${FFX_TAG}`;
const FFX_MEDIA = FFX_RAW;
const FFX_FILES = [
  { url: `${FFX_MEDIA}/Kits/FidelityFX/signedbin/amd_fidelityfx_loader_vk.dll`, dest: 'bin/amd_fidelityfx_loader_vk.dll', minBytes: 16_384 },
  { url: `${FFX_MEDIA}/Kits/FidelityFX/signedbin/amd_fidelityfx_upscaler_vk.dll`, dest: 'bin/amd_fidelityfx_upscaler_vk.dll', minBytes: 1_000_000 },
  { url: `${FFX_RAW}/Kits/FidelityFX/api/include/ffx_api.h`, dest: 'include/ffx_api.h', minBytes: 512 },
  { url: `${FFX_RAW}/Kits/FidelityFX/api/include/ffx_api_types.h`, dest: 'include/ffx_api_types.h', minBytes: 512 },
  { url: `${FFX_RAW}/Kits/FidelityFX/api/include/ffx_api_loader.h`, dest: 'include/ffx_api_loader.h', minBytes: 256 },
  { url: `${FFX_RAW}/Kits/FidelityFX/api/include/vk/ffx_api_vk.h`, dest: 'include/vk/ffx_api_vk.h', minBytes: 512 },
  { url: `${FFX_RAW}/Kits/FidelityFX/upscalers/include/ffx_upscale.h`, dest: 'include/ffx_upscale.h', minBytes: 512 },
];

const DLSS_TAG = 'v310.9.16';
const DLSS_RAW = `https://raw.githubusercontent.com/NVIDIA/DLSS/${DLSS_TAG}`;
const DLSS_MEDIA = DLSS_RAW;
const DLSS_FILES = [
  { url: `${DLSS_MEDIA}/lib/Windows_x86_64/rel/nvngx_dlss.dll`, dest: 'bin/nvngx_dlss.dll', minBytes: 10_000_000 },
  { url: `${DLSS_MEDIA}/lib/Windows_x86_64/x64/nvsdk_ngx_d.lib`, dest: 'lib/nvsdk_ngx_d.lib', minBytes: 500_000 },
  { url: `${DLSS_RAW}/include/nvsdk_ngx.h`, dest: 'include/nvsdk_ngx.h', minBytes: 512 },
  { url: `${DLSS_RAW}/include/nvsdk_ngx_defs.h`, dest: 'include/nvsdk_ngx_defs.h', minBytes: 512 },
  { url: `${DLSS_RAW}/include/nvsdk_ngx_defs_vk.h`, dest: 'include/nvsdk_ngx_defs_vk.h', minBytes: 256 },
  { url: `${DLSS_RAW}/include/nvsdk_ngx_params.h`, dest: 'include/nvsdk_ngx_params.h', minBytes: 512 },
  { url: `${DLSS_RAW}/include/nvsdk_ngx_vk.h`, dest: 'include/nvsdk_ngx_vk.h', minBytes: 512 },
  { url: `${DLSS_RAW}/include/nvsdk_ngx_helpers.h`, dest: 'include/nvsdk_ngx_helpers.h', minBytes: 512 },
  { url: `${DLSS_RAW}/include/nvsdk_ngx_helpers_vk.h`, dest: 'include/nvsdk_ngx_helpers_vk.h', minBytes: 512 },
  { url: `${DLSS_RAW}/include/nvsdk_ngx_loader.h`, dest: 'include/nvsdk_ngx_loader.h', minBytes: 256 },
];

function downloadFile(uri, outputPath) {
  fs.mkdirSync(path.dirname(outputPath), { recursive: true });
  const partial = `${outputPath}.partial`;
  fs.rmSync(partial, { force: true });
  const curl = process.platform === 'win32' ? 'curl.exe' : 'curl';
  run(curl, [
    '--fail',
    '--location',
    '--silent',
    '--show-error',
    '--retry',
    '3',
    '--connect-timeout',
    '20',
    '--output',
    partial,
    uri,
  ]);
  fs.renameSync(partial, outputPath);
}

function bootstrapPackage(name, versionTag, files) {
  const destRoot = path.join(dependencyRoot, name);
  const markerPath = path.join(destRoot, markerName);
  const allPresent =
    fs.existsSync(markerPath) &&
    fs.readFileSync(markerPath, 'utf8').trim() === versionTag &&
    files.every((f) => {
      const p = path.join(destRoot, f.dest);
      return fs.existsSync(p) && fs.statSync(p).size >= f.minBytes;
    });
  if (allPresent) {
    console.log(`[upscalers] ${name} (${versionTag}) already present.`);
    return;
  }

  console.log(`[upscalers] Downloading ${name} (${versionTag})...`);
  for (const f of files) {
    const out = path.join(destRoot, f.dest);
    if (fs.existsSync(out) && fs.statSync(out).size >= f.minBytes) {
      continue;
    }
    downloadFile(f.url, out);
    const size = fs.statSync(out).size;
    if (size < f.minBytes) {
      fs.rmSync(out, { force: true });
      throw new Error(`Downloaded ${f.dest} too small (${size} bytes < ${f.minBytes}); LFS pointer or download error.`);
    }
  }
  fs.writeFileSync(markerPath, versionTag, 'utf8');
  console.log(`[upscalers] Installed ${name} (${versionTag}) to ${destRoot}`);
}

export function bootstrapUpscalers() {
  if (process.platform !== 'win32') {
    console.log('[upscalers] Skipping Windows prebuilt upscaler SDKs on non-Windows host.');
    return;
  }
  bootstrapPackage('fsr3', `ffx-sdk-${FFX_TAG}`, FFX_FILES);
  bootstrapPackage('dlss', `nvidia-dlss-${DLSS_TAG}`, DLSS_FILES);
}

if (isMain(import.meta.url)) {
  bootstrapUpscalers();
}
