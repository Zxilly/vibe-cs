import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { useLayoutEffect, useRef } from 'react';

import { translateCamera, type FreeCameraControl, type FreeCameraKey } from './freeCamera';

const navigationKeys = new Set(['KeyW', 'KeyA', 'KeyS', 'KeyD', 'KeyQ', 'KeyE',
  'ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'KeyZ', 'KeyX']);
const clampPitch = (value: number) => Math.max(-89.9, Math.min(89.9, value));

export function FreeCameraOverlay({ control }: { control: FreeCameraControl }) {
  const viewport = useRef<HTMLDivElement>(null);
  const current = useRef(control);
  useLayoutEffect(() => { current.current = control; }, [control]);

  // Mouse, keyboard and zoom can overlap. End the edit only once all inputs are idle.
  useLayoutEffect(() => {
    const element = viewport.current!;
    const keys = new Set<string>();
    let drag: { id: number; x: number; y: number; mode: 'pan' | 'roll' | 'rotate' } | null = null;
    let draft: FreeCameraKey | null = null;
    let zoomTimer: number | undefined;
    let frame = 0;
    let last = 0;
    let fast = false;
    const pose = () => draft ?? current.current.pose;
    const preview = (next: FreeCameraKey) => {
      draft = next;
      current.current.onPreview(next);
    };
    function finish() {
      if (draft === null || drag || keys.size || zoomTimer !== undefined) return;
      const key = draft;
      draft = null;
      current.current.onCommit(key);
      current.current.onPreview(null);
    }
    function cancel() {
      const pointer = drag?.id;
      drag = null;
      if (pointer !== undefined && element.hasPointerCapture(pointer)) element.releasePointerCapture(pointer);
      keys.clear();
      cancelAnimationFrame(frame);
      window.clearTimeout(zoomTimer);
      zoomTimer = undefined;
      if (draft) current.current.onPreview(null);
      draft = null;
    }
    function down(event: PointerEvent) {
      if (drag || event.button > 2) return;
      event.preventDefault();
      event.stopPropagation();
      element.focus({ preventScroll: true });
      element.setPointerCapture(event.pointerId);
      drag = { id: event.pointerId, x: event.clientX, y: event.clientY,
        mode: event.altKey ? 'roll' : event.shiftKey || event.button !== 0 ? 'pan' : 'rotate' };
    }
    function move(event: PointerEvent) {
      if (!drag || event.pointerId !== drag.id) return;
      event.stopPropagation();
      const dx = event.clientX - drag.x;
      const dy = event.clientY - drag.y;
      if (!dx && !dy) return;
      drag.x = event.clientX;
      drag.y = event.clientY;
      const p = pose();
      const speed = p.fov / Math.max(1, element.clientWidth);
      if (drag.mode === 'pan') preview(translateCamera(p, 0, dx * speed * 3, -dy * speed * 3));
      else if (drag.mode === 'roll') preview({ ...p, roll: p.roll + dx * 0.25 });
      else preview({ ...p, yaw: p.yaw - dx * speed, pitch: clampPitch(p.pitch + dy * speed) });
    }
    function up(event: PointerEvent) {
      if (drag?.id !== event.pointerId) return;
      event.stopPropagation();
      drag = null;
      finish();
    }
    function lost(event: PointerEvent) {
      if (drag?.id === event.pointerId) cancel();
    }
    function wheel(event: WheelEvent) {
      if (event.ctrlKey || event.metaKey || !event.deltaY) return;
      event.preventDefault();
      event.stopPropagation();
      element.focus({ preventScroll: true });
      zoom(event.deltaMode === 0 ? event.deltaY / 50 : Math.sign(event.deltaY) * 2);
    }
    function zoom(delta: number) {
      const p = pose();
      const fov = Math.max(10, Math.min(170, p.fov + delta));
      if (p.fov === fov) return;
      preview({ ...p, fov });
      window.clearTimeout(zoomTimer);
      zoomTimer = window.setTimeout(() => { zoomTimer = undefined; finish(); }, 200);
    }
    const axis = (plus: string, minus: string) => Number(keys.has(plus)) - Number(keys.has(minus));
    function fly(now: number) {
      const seconds = Math.min(0.05, (now - last) / 1000);
      last = now;
      const step = seconds * (fast ? 900 : 240);
      const turn = seconds * 75;
      const p = translateCamera(pose(), axis('KeyW', 'KeyS') * step,
        axis('KeyD', 'KeyA') * step, axis('KeyE', 'KeyQ') * step);
      preview({ ...p, yaw: p.yaw + axis('ArrowLeft', 'ArrowRight') * turn,
        pitch: clampPitch(p.pitch + axis('ArrowDown', 'ArrowUp') * turn),
        roll: p.roll + axis('KeyX', 'KeyZ') * turn });
      frame = requestAnimationFrame(fly);
    }
    function keyDown(event: KeyboardEvent) {
      fast = event.shiftKey;
      if (event.code === 'Escape') { event.stopPropagation(); cancel(); return; }
      if (event.code === 'Equal' || event.code === 'Minus') {
        if (event.ctrlKey || event.metaKey) return;
        event.preventDefault();
        event.stopPropagation();
        zoom(event.code === 'Equal' ? -2 : 2);
        return;
      }
      if (!navigationKeys.has(event.code) || event.ctrlKey || event.metaKey || event.altKey) return;
      event.preventDefault();
      event.stopPropagation();
      const start = keys.size === 0;
      keys.add(event.code);
      if (start) { last = performance.now() - 16; fly(performance.now()); }
    }
    function keyUp(event: KeyboardEvent) {
      fast = event.shiftKey;
      if (!keys.delete(event.code)) return;
      event.stopPropagation();
      if (!keys.size) { cancelAnimationFrame(frame); finish(); }
    }
    const controller = new AbortController();
    const options = { signal: controller.signal };
    element.addEventListener('pointerdown', down, options);
    element.addEventListener('pointermove', move, options);
    element.addEventListener('pointerup', up, options);
    element.addEventListener('pointercancel', lost, options);
    element.addEventListener('lostpointercapture', lost, options);
    element.addEventListener('wheel', wheel, { ...options, passive: false });
    element.addEventListener('keydown', keyDown, options);
    element.addEventListener('keyup', keyUp, options);
    element.addEventListener('blur', cancel, options);
    window.addEventListener('blur', cancel, options);
    return () => { controller.abort(); cancel(); };
  }, [control.pose.tick]);

  return (
    <div ref={viewport} data-free-camera="" tabIndex={0} role="application" aria-label={t`自由摄像机`}
      className="absolute inset-0 cursor-grab touch-none select-none outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-accent active:cursor-grabbing">
      <span className="pointer-events-none absolute bottom-2 left-2 right-2 mx-auto w-fit rounded bg-media/90 px-2 py-1 text-center text-xs text-on-media">
        <Trans>拖动旋转 · 右键平移 · Alt 拖动倾斜 · WASD 移动 · Q/E 升降 · 滚轮视角 · Esc 取消</Trans>
        <span className="ml-2 tabular-nums">FOV {control.pose.fov.toFixed(1)}°</span>
      </span>
    </div>
  );
}
