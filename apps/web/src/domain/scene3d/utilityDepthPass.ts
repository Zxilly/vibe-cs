import {
  DepthTexture, Matrix4, RedFormat, UnsignedIntType,
  type PerspectiveCamera, type Scene,
} from 'three';
import { RenderTarget, type WebGPURenderer } from 'three/webgpu';

import type { MapSceneObjects } from './mapSceneObjects';
import type { UtilityEffects } from './utilityEffects';

const UTILITY_DEPTH_CONFIG = {
  /** Wait for two full passes at the same view before paying to populate a cache. */
  stationaryFramesThreshold: 3,
} as const;

function depthTarget(width: number, height: number): RenderTarget {
  // Smoke only samples the depth attachment. One color channel is enough.
  return new RenderTarget(width, height, {
    format: RedFormat,
    depthTexture: new DepthTexture(width, height, UnsignedIntType),
  });
}

/** Resolve the depth sampled by smoke and puffs, including moving occluders. */
export class UtilityDepthPass {
  private frameDepth: RenderTarget | null = null;
  private mapDepth: RenderTarget | null = null;
  private readonly projection = new Matrix4();
  private readonly view = new Matrix4();
  private width = 0;
  private height = 0;
  private cutHeight = 0;
  private stationaryFrames = 0;
  private mapDepthValid = false;

  constructor(private readonly renderer: WebGPURenderer, private readonly scene: Scene) {}

  render(
    camera: PerspectiveCamera, effects: UtilityEffects, map: MapSceneObjects | null,
    width: number, height: number, cutHeight: number,
  ): DepthTexture | null {
    if (!effects.needsSceneDepth(camera)) {
      this.stationaryFrames = 0;
      return null;
    }

    const target = this.frameDepth ??= depthTarget(width, height);
    target.setSize(width, height);
    effects.root.visible = false;
    try {
      if (map !== null && map.depthIsStatic && this.viewIsStationary(camera, width, height, cutHeight)) {
        const cached = this.mapDepth ??= depthTarget(width, height);
        if (!this.mapDepthValid) {
          cached.setSize(width, height);
          this.renderMapDepth(map, camera, cached);
          this.mapDepthValid = true;
        }
        this.renderMovingDepth(map, camera, cached, target);
      } else {
        this.renderDepth(camera, target, map);
      }
    } finally {
      effects.root.visible = true;
    }
    return target.depthTexture;
  }

  private viewIsStationary(camera: PerspectiveCamera, width: number, height: number, cutHeight: number): boolean {
    if (width !== this.width || height !== this.height || cutHeight !== this.cutHeight
      || !camera.projectionMatrix.equals(this.projection) || !camera.matrixWorldInverse.equals(this.view)) {
      this.width = width;
      this.height = height;
      this.cutHeight = cutHeight;
      this.projection.copy(camera.projectionMatrix);
      this.view.copy(camera.matrixWorldInverse);
      this.stationaryFrames = 0;
      this.mapDepthValid = false;
    }

    if (this.stationaryFrames < UTILITY_DEPTH_CONFIG.stationaryFramesThreshold) this.stationaryFrames += 1;
    return this.stationaryFrames >= UTILITY_DEPTH_CONFIG.stationaryFramesThreshold;
  }

  private renderDepth(camera: PerspectiveCamera, target: RenderTarget, map: MapSceneObjects | null): void {
    this.renderer.setRenderTarget(target);
    map?.setDepthPass(true);
    try {
      this.renderer.clear();
      this.renderer.render(this.scene, camera);
    } finally {
      this.renderer.setRenderTarget(null);
      map?.setDepthPass(false);
    }
  }

  private renderMapDepth(map: MapSceneObjects, camera: PerspectiveCamera, target: RenderTarget): void {
    const moving = this.scene.children.filter((object) => object !== map.root && object.visible);
    for (const object of moving) object.visible = false;
    try {
      this.renderDepth(camera, target, map);
    } finally {
      for (const object of moving) object.visible = true;
    }
  }

  private renderMovingDepth(
    map: MapSceneObjects, camera: PerspectiveCamera, cached: RenderTarget, target: RenderTarget,
  ): void {
    // The copy binds the framebuffers temporarily. Bind the frame target afterwards.
    this.renderer.setScissorTest(false);
    this.renderer.copyTextureToTexture(cached.depthTexture!, target.depthTexture!);
    this.renderer.setRenderTarget(target);
    map.root.visible = false;
    try {
      this.renderer.render(this.scene, camera);
    } finally {
      map.root.visible = true;
      this.renderer.setRenderTarget(null);
    }
  }

  resetMap(): void {
    this.stationaryFrames = 0;
    this.mapDepthValid = false;
    this.mapDepth?.dispose();
    this.mapDepth = null;
  }

  dispose(): void {
    this.resetMap();
    this.frameDepth?.dispose();
  }
}
