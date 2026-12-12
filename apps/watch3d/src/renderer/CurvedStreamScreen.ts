import {
  AdditiveBlending, BackSide, CylinderGeometry, DoubleSide, Group, Mesh, MeshBasicMaterial,
  MeshStandardMaterial, PlaneGeometry, SRGBColorSpace, Vector3, VideoTexture,
} from 'three';
import { disposeTree, paintedTexture } from './resources';

export const SCREEN_WIDTH = 16;
export const SCREEN_HEIGHT = SCREEN_WIDTH * 9 / 16;
export const SCREEN_CENTER = new Vector3(0, 6.1, -5.8);
const RADIUS = 28;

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
    const sky = ctx.createRadialGradient(960, 510, 10, 960, 510, 1050);
    sky.addColorStop(0, '#12323b');
    sky.addColorStop(1, '#08101b');
    ctx.fillStyle = sky;
    ctx.fillRect(0, 0, 1920, 1080);
    ctx.translate(960, 540);
    ctx.fillStyle = '#78c3cd1a';
    for (let i = -16; i <= 16; i++) {
      ctx.fillRect(i * 60, -540, 1.5, 1080);
      ctx.fillRect(-960, i * 60, 1920, 1.5);
    }
    const wave = ctx.createLinearGradient(-960, 0, 960, 0);
    wave.addColorStop(0, '#348fea');
    wave.addColorStop(0.5, '#48e6bd');
    wave.addColorStop(1, '#76afff');
    ctx.strokeStyle = wave;
    ctx.lineWidth = 2;
    for (let i = 0; i < 44; i++) {
      ctx.globalAlpha = 0.08 + 0.24 * (i / 44) ** 3;
      ctx.beginPath();
      for (let x = -960; x <= 960; x += 4) {
        const y = Math.sin(x / 195 + i / 17) * Math.sin(x / 410) ** 2 * 165
          + Math.sin(x / 86 - i / 12) * 29 + i * 2 - 38;
        ctx.lineTo(x, y);
      }
      ctx.stroke();
    }
    ctx.globalAlpha = 1;
    ctx.fillStyle = '#0c212e';
    ctx.lineWidth = 4;
    ctx.beginPath();
    ctx.arc(0, 0, 91, 0, Math.PI * 2);
    ctx.fill();
    ctx.stroke();
    ctx.fillStyle = '#92f8df';
    for (let i = -3; i <= 3; i++) {
      const height = [84, 46, 64, 26][Math.abs(i)];
      ctx.beginPath();
      ctx.roundRect(i * 14 - 4, -height / 2, 8, height, 4);
      ctx.fill();
    }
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
    const bezel = new Mesh(panel(0.13), new MeshStandardMaterial({ color: 0x253440,
      metalness: 0.8, roughness: 0.32, side: DoubleSide }));
    bezel.position.z = -0.05;
    const edge = new Mesh(panel(0.155), new MeshBasicMaterial({ color: 0x538a9a, side: DoubleSide }));
    edge.position.z = -0.065;
    const halo = paintedTexture(512, 320, (ctx) => {
      ctx.shadowBlur = 36;
      ctx.shadowColor = ctx.fillStyle = '#259dba';
      ctx.fillRect(70, 55, 372, 210);
      ctx.clearRect(70, 55, 372, 210);
    });
    const glow = new Mesh(new PlaneGeometry(21.8, 13.7), new MeshBasicMaterial({
      map: halo, blending: AdditiveBlending, transparent: true, opacity: 0.38, depthWrite: false,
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
