/// <reference types="vite-plugin-monkey/client" />
import '../src/i18n/panel.ts';
import { unsafeWindow } from '$';
import { BRIDGE_LATEST_VERSION, type Watch3DBridge } from '../src/types/bridge';
import { resolveDouyuStream } from './douyu-resolver';
import { fetchBinary, fetchText, openStream } from './gm-fetch-bridge';
import { installEmbedClock, isWatchOrigin } from './embed-clock';
import { isPlatformOrigin } from '../src/player/platform';
import { installWatchPanel } from './watch-panel';

if (window !== window.top) {
  installEmbedClock();
} else if (isWatchOrigin(location.origin)) {
  const bridge: Watch3DBridge = Object.freeze({
    version: BRIDGE_LATEST_VERSION, resolveDouyuStream, fetchBinary, fetchText, openStream,
  });
  window.__CS_WATCH3D_BRIDGE__ = unsafeWindow.__CS_WATCH3D_BRIDGE__ = bridge;
  window.dispatchEvent(new CustomEvent('cs-watch3d-bridge-ready'));
} else if (isPlatformOrigin(location.origin)) {
  installWatchPanel();
}
