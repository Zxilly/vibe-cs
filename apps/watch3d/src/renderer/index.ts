import type { Watch3DRendererHandle } from '../types/runtime';
import { ArenaScene } from './ArenaScene';

export function mountWatch3DRenderer(
  container: HTMLElement,
  videoElement: HTMLVideoElement,
): Watch3DRendererHandle {
  return new ArenaScene(container, videoElement);
}
