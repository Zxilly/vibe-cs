import type { RendererEvents, Watch3DRendererHandle } from '../types/runtime';
import { ArenaScene } from './ArenaScene';

export function mountWatch3DRenderer(
  container: HTMLElement,
  videoElement: HTMLVideoElement,
  events: RendererEvents,
): Watch3DRendererHandle {
  return new ArenaScene(container, videoElement, events);
}
