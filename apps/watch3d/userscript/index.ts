/// <reference types="vite-plugin-monkey/client" />
import { unsafeWindow } from '$';
import type { Watch3DBridge } from '../src/types/bridge';
import { resolveDouyuStream } from './douyu-resolver';
import { fetchBinary, fetchText, openStream } from './gm-fetch-bridge';

const bridge: Watch3DBridge = Object.freeze({
  version: '0.1.2', resolveDouyuStream, fetchBinary, fetchText, openStream,
});
window.__CS_WATCH3D_BRIDGE__ = unsafeWindow.__CS_WATCH3D_BRIDGE__ = bridge;
window.dispatchEvent(new CustomEvent('cs-watch3d-bridge-ready'));
