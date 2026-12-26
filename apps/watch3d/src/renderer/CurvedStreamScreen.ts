import {
  AdditiveBlending, BackSide, CylinderGeometry, DoubleSide, Group, Mesh, MeshBasicMaterial,
  MeshStandardMaterial, PlaneGeometry, SRGBColorSpace, Vector3, VideoTexture,
} from 'three';
import { disposeTree, paintedTexture } from './resources';
import { TABLE_WIDTH } from './coords';

export const SCREEN_WIDTH = 21.6;
export const SCREEN_HEIGHT = SCREEN_WIDTH * 9 / 16;
const RADIUS = SCREEN_WIDTH * 1.75;
export const SCREEN_DEPTH = RADIUS * (1 - Math.cos(SCREEN_WIDTH / (2 * RADIUS)));
export const SCREEN_CENTER = new Vector3(0, SCREEN_HEIGHT / 2 + 2, -TABLE_WIDTH / 2 - SCREEN_DEPTH - 0.4);

function panel(margin: number) {
  const arc = (SCREEN_WIDTH + 2 * margin) / RADIUS;
  const surface = new CylinderGeometry(RADIUS, RADIUS, SCREEN_HEIGHT + 2 * margin,
    96, 1, true, Math.PI - arc / 2, arc);
  surface.translate(0, 0, RADIUS);
  // Viewed from inside the cylinder, increasing theta runs right to left.
  const uv = surface.getAttribute('uv');
  for (let i = 0; i < uv.count; i++) uv.setX(i, 1 - uv.getX(i));
  return surface;
}

function standby() {
  return paintedTexture(1920, 1080, (ctx) => {
    const bg = ctx.createRadialGradient(960, 520, 40, 960, 540, 1180);
    bg.addColorStop(0, '#16171a');
    bg.addColorStop(1, '#0c0d0f');
    ctx.fillStyle = bg;
    ctx.fillRect(0, 0, 1920, 1080);

    // Subtle matte cinema play glyph + calm caption (YouTube VR standby style)
    ctx.translate(960, 520);
    ctx.fillStyle = 'rgba(255, 255, 255, 0.06)';
    ctx.beginPath();
    ctx.arc(0, 0, 56, 0, Math.PI * 2);
    ctx.fill();

    ctx.fillStyle = 'rgba(255, 255, 255, 0.36)';
    ctx.beginPath();
    ctx.moveTo(-14, -20);
    ctx.lineTo(22, 0);
    ctx.lineTo(-14, 20);
    ctx.closePath();
    ctx.fill();

    ctx.fillStyle = 'rgba(255, 255, 255, 0.28)';
    ctx.font = '500 24px system-ui, -apple-system, sans-serif';
    ctx.textAlign = 'center';
    ctx.textBaseline = 'middle';
    ctx.fillText('Watch3D', 0, 96);
  });
}

export class CurvedStreamScreen {
  readonly root = new Group();
  private readonly idle = standby();
  private readonly display = new MeshBasicMaterial({ map: this.idle, side: BackSide, fog: false });
  private video: HTMLVideoElement | null = null;
  private texture?: VideoTexture;

  constructor() {
    this.root.position.copy(SCREEN_CENTER);
    const bezel = new Mesh(panel(0.11), new MeshStandardMaterial({ color: 0x16171a,
      metalness: 0.45, roughness: 0.55, side: DoubleSide }));
    bezel.position.z = -0.04;
    const edge = new Mesh(panel(0.13), new MeshBasicMaterial({ color: 0x2c2e33, side: DoubleSide }));
    edge.position.z = -0.055;
    const halo = paintedTexture(512, 320, (ctx) => {
      ctx.shadowBlur = 42;
      ctx.shadowColor = ctx.fillStyle = '#ffffff';
      ctx.fillRect(74, 58, 364, 204);
      ctx.clearRect(74, 58, 364, 204);
    });
    const glow = new Mesh(new PlaneGeometry(SCREEN_WIDTH * 1.34, SCREEN_HEIGHT * 1.49), new MeshBasicMaterial({
      map: halo, blending: AdditiveBlending, transparent: true, opacity: 0.08, depthWrite: false,
    }));
    glow.position.z = -0.12;
    this.root.add(glow, edge, bezel, new Mesh(panel(0), this.display));
  }

  private clearTexture = () => {
    if (this.display.map !== this.idle) this.display.needsUpdate = true;
    this.display.map = this.idle;
    this.texture?.dispose();
    this.texture = undefined;
  };

  setVideoElement(video: HTMLVideoElement | null) {
    if (this.video === video) return;
    this.video?.removeEventListener('resize', this.clearTexture);
    this.clearTexture();
    this.video = video;
    video?.addEventListener('resize', this.clearTexture);
  }

  update(time: number) {
    const video = this.video;
    const playing = video && !video.paused && !video.ended && !video.error
      && video.readyState >= video.HAVE_CURRENT_DATA;
    if (playing && !this.texture) {
      this.texture = new VideoTexture(video);
      this.texture.colorSpace = SRGBColorSpace;
      this.texture.needsUpdate = true;
    }
    const map = playing && this.texture ? this.texture : this.idle;
    if (this.display.map !== map) {
      this.display.map = map;
      this.display.needsUpdate = true; // VideoTexture uses a different sRGB decode shader.
    }
    this.display.color.setScalar(playing ? 1 : 0.94 + Math.sin(time * 1.8) * 0.12);
  }

  dispose() {
    this.setVideoElement(null);
    disposeTree(this.root);
  }
}
