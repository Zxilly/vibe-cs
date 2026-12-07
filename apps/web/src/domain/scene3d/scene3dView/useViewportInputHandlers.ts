import {
  useRef,
  type KeyboardEvent as ReactKeyboardEvent,
  type PointerEvent as ReactPointerEvent,
  type RefObject,
  type WheelEvent as ReactWheelEvent,
} from 'react';

import type { NativeScene3DApi } from '../nativeScene3d';
import type { Scene3DMode } from '../types';
import { SCENE3D_MODES } from './cameraMath';

const ARROW_PAN_DELTA: Readonly<Record<string, readonly [number, number]>> = {
  ArrowLeft: [48, 0],
  ArrowRight: [-48, 0],
  ArrowUp: [0, 48],
  ArrowDown: [0, -48],
};

const FLY_KEYS = new Set(['KeyW', 'KeyA', 'KeyS', 'KeyD', 'KeyQ', 'KeyE']);

export interface UseViewportInputHandlersParams {
  readonly api: NativeScene3DApi;
  readonly viewportId: string;
  readonly mode: Scene3DMode;
  readonly pressedKeysRef: RefObject<Set<string>>;
  readonly wakeFlyLoopRef: RefObject<(() => void) | null>;
  readonly onSelectPlayer: ((playerId: string) => void) | undefined;
  readonly requestRender: () => void;
}

export function useViewportInputHandlers({
  api,
  viewportId,
  mode,
  pressedKeysRef,
  wakeFlyLoopRef,
  onSelectPlayer,
  requestRender,
}: UseViewportInputHandlersParams) {
  const dragRef = useRef<{ pointerId: number; button: number; x: number; y: number; moved: boolean } | null>(null);

  const handleViewportKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (!api.available || mode === SCENE3D_MODES.camera) return;
    if (event.metaKey || event.ctrlKey || event.altKey) return;

    const arrow = ARROW_PAN_DELTA[event.key];
    if (arrow !== undefined) {
      event.preventDefault();
      event.stopPropagation();
      void api
        .cameraInput(viewportId, { kind: 'pan', dx: arrow[0], dy: arrow[1] })
        .then(() => requestRender());
      return;
    }

    if (mode === SCENE3D_MODES.free && FLY_KEYS.has(event.code)) {
      event.preventDefault();
      event.stopPropagation();
      pressedKeysRef.current.add(event.code);
      wakeFlyLoopRef.current?.();
    }
  };

  const handleViewportKeyUp = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (FLY_KEYS.has(event.code)) {
      pressedKeysRef.current.delete(event.code);
    }
  };

  const handleViewportBlur = () => {
    pressedKeysRef.current.clear();
  };

  const handlePointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (!api.available || mode === SCENE3D_MODES.camera) return;
    event.currentTarget.focus({ preventScroll: true });
    event.currentTarget.setPointerCapture(event.pointerId);
    dragRef.current = {
      pointerId: event.pointerId,
      button: event.button,
      x: event.clientX,
      y: event.clientY,
      moved: false,
    };
  };

  const handlePointerMove = (event: ReactPointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current;
    if (drag === null || drag.pointerId !== event.pointerId || !api.available) return;
    const dx = event.clientX - drag.x;
    const dy = event.clientY - drag.y;
    if (Math.abs(dx) > 2 || Math.abs(dy) > 2) drag.moved = true;
    drag.x = event.clientX;
    drag.y = event.clientY;
    if (drag.button === 2 || drag.button === 1 || event.shiftKey) {
      void api.cameraInput(viewportId, { kind: 'pan', dx, dy }).then(() => requestRender());
    } else {
      void api.cameraInput(viewportId, { kind: 'orbit', dx, dy }).then(() => requestRender());
    }
  };

  const handlePointerUp = (event: ReactPointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current;
    if (drag === null || drag.pointerId !== event.pointerId) return;
    dragRef.current = null;
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
    if (!drag.moved && drag.button === 0 && onSelectPlayer !== undefined && api.available) {
      const rect = event.currentTarget.getBoundingClientRect();
      if (rect.width > 0 && rect.height > 0) {
        const u = (event.clientX - rect.left) / rect.width;
        const v = (event.clientY - rect.top) / rect.height;
        void api.pickPlayer(viewportId, u, v).then((picked) => {
          if (picked !== null) onSelectPlayer(picked);
        });
      }
    }
  };

  const handleWheel = (event: ReactWheelEvent<HTMLDivElement>) => {
    if (!api.available || mode === SCENE3D_MODES.camera) return;
    void api.cameraInput(viewportId, { kind: 'zoom', delta: event.deltaY }).then(() => requestRender());
  };

  return {
    handleViewportKeyDown,
    handleViewportKeyUp,
    handleViewportBlur,
    handlePointerDown,
    handlePointerMove,
    handlePointerUp,
    handleWheel,
  };
}
