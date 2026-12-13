import { Group, PerspectiveCamera, type WebGPURenderer } from 'three/webgpu';
import type { RendererEvents } from '../types/runtime';
import { TABLE_WIDTH } from './coords';
import { TRANSLUCENT_LAYER } from './quality';

export class WebXRBridge {
  readonly xrRig = new Group();
  readonly camera = new PerspectiveCamera(60, 1, 0.03, 30);
  private supported = false;
  private entering = false;
  private disposed = false;

  constructor(private readonly xr: WebGPURenderer['xr'], private readonly changed: RendererEvents['onXRChange']) {
    xr.enabled = true;
    // Local space starts at seated eye level. Ten scene units per metre gives
    // a 1.74 m table, 46 cm below the eyes and 38 cm beyond the viewer.
    xr.setReferenceSpaceType('local');
    this.xrRig.scale.setScalar(10);
    this.xrRig.position.set(0, 4.6, TABLE_WIDTH / 2 + 3.8);
    this.camera.layers.enable(TRANSLUCENT_LAYER);
    this.xrRig.add(this.camera);
    xr.addEventListener('sessionstart', this.notify);
    xr.addEventListener('sessionend', this.notify);
    navigator.xr?.addEventListener?.('devicechange', this.probe);
    void this.probe();
  }

  get isXRSupported() { return this.supported; }
  get isXRPresenting() { return this.xr.isPresenting; }

  private notify = () => this.changed(this.supported, this.xr.isPresenting);

  private probe = async () => {
    try {
      this.supported = !!(await navigator.xr?.isSessionSupported('immersive-vr'));
    } catch {
      this.supported = false;
    }
    if (!this.disposed) this.notify();
  };

  async enterXR() {
    if (!navigator.xr || !this.supported || this.entering || this.xr.getSession() || this.disposed) return;
    this.entering = true;
    try {
      const session = await navigator.xr.requestSession('immersive-vr');
      if (this.disposed) return await session.end();
      try {
        await this.xr.setSession(session);
      } catch (error) {
        await session.end().catch(() => {});
        throw error;
      }
    } finally {
      this.entering = false;
    }
  }

  async exitXR() {
    await this.xr.getSession()?.end();
  }

  dispose() {
    this.disposed = true;
    navigator.xr?.removeEventListener?.('devicechange', this.probe);
    this.xr.removeEventListener('sessionstart', this.notify);
    this.xr.removeEventListener('sessionend', this.notify);
    void this.exitXR().catch(() => {});
  }
}
