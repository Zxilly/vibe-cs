import { cleanup } from '@testing-library/react';
import { afterEach, beforeEach, vi } from 'vitest';

import type { ReplayFrameRecord } from '../../../../shared/desktop/dto';
import { setNativeScene3DApiForTests, type NativeScene3DApi } from '../../nativeScene3d';

export function makeFramePacket(width = 4, height = 4): ArrayBuffer {
  const buf = new ArrayBuffer(8 + width * height * 4);
  const header = new Uint32Array(buf, 0, 2);
  header[0] = width;
  header[1] = height;
  const pixels = new Uint8Array(buf, 8);
  pixels.fill(200);
  return buf;
}

export function makeMockApi(): NativeScene3DApi {
  return {
    available: true,
    info: vi.fn().mockResolvedValue({
      adapterName: 'NVIDIA GeForce RTX 5060 Ti',
      backend: 'Vulkan',
      hasPipelineCache: true,
      pipelineCompileMs: 66.8,
      loadedMap: 'de_inferno',
      mapUploadMs: 358.6,
    }),
    createViewport: vi.fn().mockResolvedValue(undefined),
    destroyViewport: vi.fn().mockResolvedValue(undefined),
    renderFrame: vi.fn().mockImplementation(() => Promise.resolve(makeFramePacket(4, 4))),
    loadMap: vi.fn().mockResolvedValue(358.6),
    unloadMap: vi.fn().mockResolvedValue(undefined),
    setFrame: vi.fn().mockResolvedValue(undefined),
    cameraInput: vi.fn().mockResolvedValue(undefined),
    setQuality: vi.fn().mockResolvedValue(undefined),
    pickPlayer: vi.fn().mockResolvedValue('p1'),
  };
}

export const sampleFrames: readonly ReplayFrameRecord[] = [
  {
    tick: 100,
    players: [
      {
        id: 'p1',
        name: 'Alpha',
        team: 'A',
        side: 'CT',
        position: [100, 200, 10],
        yaw: 90,
        pitch: 0,
        health: 100,
        armor: 100,
        alive: true,
        weapon: 'weapon_ak47',
        input: null,
        character: null,
        duck: 0,
        weapon_item: null,
        weapon_paint: null,
      },
    ],
    projectiles: [],
    bomb: null,
  },
];

export function setupScene3DCanvasMocks() {
  const putImageDataSpy = vi.fn();

  beforeEach(() => {
    vi.clearAllMocks();
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue({
      x: 0,
      y: 0,
      left: 0,
      top: 0,
      right: 800,
      bottom: 600,
      width: 800,
      height: 600,
      toJSON: () => ({}),
    });
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue({
      putImageData: putImageDataSpy,
    } as unknown as CanvasRenderingContext2D);
    if (typeof globalThis.ImageData === 'undefined') {
      vi.stubGlobal(
        'ImageData',
        class MockImageData {
          readonly data: Uint8ClampedArray;
          readonly width: number;
          readonly height: number;
          constructor(data: Uint8ClampedArray, width: number, height: number) {
            this.data = data;
            this.width = width;
            this.height = height;
          }
        },
      );
    }
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
    cleanup();
    setNativeScene3DApiForTests(null);
  });

  return { putImageDataSpy };
}
