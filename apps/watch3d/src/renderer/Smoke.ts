import {
  BackSide, Color, Data3DTexture, DirectionalLight, Group, HemisphereLight, LinearFilter,
  MathUtils, Mesh, MeshBasicNodeMaterial, RedFormat, RepeatWrapping, SphereGeometry, Vector3, Vector4,
} from 'three/webgpu';
import {
  Break, Fn, If, Loop, cameraFar, cameraNear, cameraPosition, clamp, dot, exp,
  float, int, length, max, min, mix, modelWorldMatrix, normalize, positionLocal,
  positionView, pow, smoothstep, texture3DLevel, uniform, uniformArray, vec3, vec4, viewZToPerspectiveDepth,
} from 'three/tsl';
import { BULLET_RADIUS, CLOUD_LIFT, HE_RADIUS, MAX_BLASTS, MAX_BULLETS } from '../cstv/smokeInteractions.ts';
import type { SandboxFrame, SandboxSmoke } from '../types/sandbox';
import type { MapTransform } from './coords';
import { TRANSLUCENT_LAYER } from './quality.ts';

const NOISE_EDGE = 32;
// A shared 32 KiB scalar field. Hardware trilinear filtering replaces eight
// procedural hashes per octave, per step. Explicit LOD allows early exits.
function noiseVolume() {
  const values = new Uint8Array(NOISE_EDGE ** 3);
  let seed = 0x71ce;
  for (let i = 0; i < values.length; i++) {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    values[i] = seed >>> 24;
  }
  const texture = new Data3DTexture(values, NOISE_EDGE, NOISE_EDGE, NOISE_EDGE);
  texture.format = RedFormat;
  texture.minFilter = texture.magFilter = LinearFilter;
  texture.wrapS = texture.wrapT = texture.wrapR = RepeatWrapping;
  texture.needsUpdate = true;
  return texture;
}

const noise = noiseVolume();
const luma = vec3(0.2125, 0.7154, 0.0721);
const vectors = (length: number) => Array.from({ length }, () => new Vector4());

export class Smoke extends Group {
  private readonly uClock = uniform(0);
  private readonly uRadius = uniform(0);
  private readonly uOpacity = uniform(0);
  private readonly uDye = uniform(new Vector4());
  private readonly uSky = uniform(new Color(0x8899aa));
  private readonly uGround = uniform(new Color(0x444444));
  private readonly uSun = uniform(new Color(0xffffff));
  private readonly uLightDir = uniform(new Vector3(0, 1, 0));
  private readonly uBlasts = uniform(0);
  private readonly uShots = uniform(0);
  private readonly origins = vectors(MAX_BLASTS);
  private readonly refill = vectors(MAX_BLASTS);
  private readonly starts = vectors(MAX_BULLETS);
  private readonly deltas = vectors(MAX_BULLETS);

  constructor() {
    super();
    const { uClock, uRadius, uOpacity, uDye, uSky, uGround, uSun, uLightDir, uBlasts, uShots } = this;
    const origins = uniformArray(this.origins, 'vec4' as const);
    const refill = uniformArray(this.refill, 'vec4' as const);
    const starts = uniformArray(this.starts, 'vec4' as const);
    const deltas = uniformArray(this.deltas, 'vec4' as const);

    // Keep the back shell so rays still cover the screen inside a cloud.
    // Test the ray entrance against the scene depth instead of the exit
    // behind the ground. This avoids a full-viewport depth copy on MSAA.
    const worldPos = modelWorldMatrix.mul(vec4(positionLocal, 1)).xyz;
    const scaleLen = max(length(modelWorldMatrix.mul(vec4(1, 0, 0, 0)).xyz), float(1e-4));
    const ray = worldPos.sub(cameraPosition).div(scaleLen);
    const rayLen = max(length(ray), float(1e-4));
    const dir = ray.div(rayLen);
    const span = min(rayLen, max(float(0), dot(positionLocal, dir).mul(2)));
    const entryZ = min(cameraNear.negate(), positionView.z.mul(rayLen.sub(span).div(rayLen)));

    const smokeOut = Fn(() => {
      const entry = positionLocal.sub(dir.mul(span));
      // Clip the column against the detonation plane. The shader has no
      // scene depth sample, so this is also the approximate receiver for HE.
      const floorSpan = max(0, entry.y.add(CLOUD_LIFT)).div(max(1e-5, dir.y.negate()));
      const stepSize = min(span, floorSpan).div(16);
      const p = entry.add(dir.mul(stepSize.mul(0.5))).toVar();
      const sum = vec3(0).toVar();
      const transmission = float(1).toVar();

      Loop(16, () => {
        const q = p.mul(3.5).sub(vec3(0.06, 0.26, 0.09).mul(uClock));
        const coarse = texture3DLevel(noise, q.div(NOISE_EDGE), 0).r;
        const fine = texture3DLevel(noise, q.mul(2.7).add(uClock.mul(0.19)).div(NOISE_EDGE), 0).r;
        const detail = coarse.mul(0.68).add(fine.mul(0.32));
        const edge = length(p.mul(vec3(1, 1.2, 1))).add(float(0.5).sub(detail).mul(0.55));
        const density = float(1).sub(smoothstep(0.54, 0.98, edge)).mul(detail).toVar();
        const pos = p.mul(uRadius);
        // smoke_ray.wgsl::eval_bullets. The final 100 units of a moving
        // channel taper towards the receiver. Age closes it over one second.
        const hole = float(0).toVar();
        Loop(int(uShots), ({ i }) => {
          const start = starts.element(i);
          const delta = deltas.element(i);
          const ap = pos.sub(start.xyz);
          const t = clamp(dot(ap, delta.xyz).mul(delta.w), 0, 1);
          const r = length(ap.sub(delta.xyz.mul(t))).div(BULLET_RADIUS);
          const tip = clamp(length(ap.sub(delta.xyz)).mul(0.01), 0, 1);
          hole.assign(max(hole, smoothstep(0, 1, tip.sub(r).sub(start.w))));
        });
        density.assign(max(0, mix(density, float(-0.05), hole)));

        // smoke_ray.wgsl::eval_he and he_surface_lighting. Preserve a
        // darkened layer along the floor while the open-air volume recovers.
        const keep = float(1).toVar();
        const residual = float(0).toVar();
        Loop(int(uBlasts), ({ i }) => {
          const blast = origins.element(i);
          const params = refill.element(i);
          const d = length(pos.sub(blast.xyz));
          If(d.lessThan(HE_RADIUS), () => {
            const near = clamp(float(1).sub(p.y.add(CLOUD_LIFT).mul(uRadius).div(48)), 0, 1).mul(params.y);
            keep.assign(min(keep, max(near, smoothstep(200, 240, d.add(blast.w)).add(params.x))));
            residual.assign(max(residual, near));
          });
        });
        density.mulAssign(mix(float(0.02), float(1), keep));
        const absorb = float(1).sub(exp(density.mul(uOpacity).mul(stepSize).mul(-12)));
        const n = normalize(p.add(detail.sub(0.5).mul(0.17))).mul(float(1).sub(residual.mul(0.5)));
        const ambient = mix(uGround, uSky, n.y.mul(0.5).add(0.5));
        const ndl = dot(n, uLightDir);
        const lobe = pow(clamp(ndl.mul(0.8).add(0.2), 0, 1), 1.5)
          .add(pow(clamp(ndl.mul(1.4).sub(0.5), 0, 1), 3));
        const lit = ambient.mul(float(1).sub(density.mul(0.5)))
          .add(uSun.mul(lobe).mul(0.175).mul(float(1).sub(hole)));
        const gain = mix(float(1), float(0.85), clamp(residual.mul(20), 0, 1)).mul(keep.mul(0.6).add(0.4));
        sum.addAssign(lit.mul(gain).mul(transmission).mul(absorb));
        transmission.mulAssign(float(1).sub(absorb));
        If(transmission.lessThan(0.009), () => {
          Break();
        });
        p.addAssign(dir.mul(stepSize));
      });

      const alpha = clamp(float(1).sub(transmission), 0, 1);
      // Three premultiplies material output. Undo the integration weight
      // once before applying the native luminance-preserving tint.
      const rgb = sum.div(max(alpha, 1e-5));
      const tinted = rgb.mul(uDye.xyz);
      const tone = tinted.mul(dot(rgb, luma).div(dot(tinted.add(0.001), luma)));
      return vec4(mix(rgb, tone, uDye.w), alpha);
    })();

    // disposeTree collects textures referenced directly by each material.
    const material = Object.assign(new MeshBasicNodeMaterial(), { smokeNoise: noise });
    material.side = BackSide;
    material.transparent = true;
    material.premultipliedAlpha = true;
    material.depthWrite = false;
    material.depthNode = viewZToPerspectiveDepth(entryZ, cameraNear, cameraFar);
    material.colorNode = smokeOut;

    const cloud = new Mesh(new SphereGeometry(1, 24, 16), material);
    cloud.position.y = CLOUD_LIFT;
    cloud.layers.set(TRANSLUCENT_LAYER);
    cloud.renderOrder = 2;
    this.add(cloud);
  }

  sync(smoke: SandboxSmoke, transform: MapTransform, frame: SandboxFrame,
    key: DirectionalLight, fill: HemisphereLight) {
    transform.source2ToSandbox(smoke.position, this.position);
    this.scale.setScalar(smoke.radius * transform.scale);
    this.uRadius.value = smoke.radius;
    this.uClock.value = frame.matchTimeSec + smoke.startTick / 100;
    this.uOpacity.value = MathUtils.clamp(smoke.opacity, 0, 1);
    const age = frame.matchTimeSec - smoke.startTick / frame.tickRate;
    const dye = 0.5 * (1 - MathUtils.smoothstep(age, 4, 18));
    if (smoke.color) this.uDye.value.set(...smoke.color, dye);
    else if (smoke.team === 'CT') this.uDye.value.set(0.79, 0.85, 0.94, dye);
    else if (smoke.team === 'T') this.uDye.value.set(0.79, 0.75, 0.68, dye);
    else this.uDye.value.set(1, 1, 1, 0);
    this.uBlasts.value = smoke.blasts?.length ?? 0;
    this.uShots.value = smoke.bullets?.length ?? 0;
    smoke.blasts?.forEach(({ offset, flash, recovery, surface }, i) => {
      this.origins[i].set(offset.x, offset.y, offset.z, flash);
      this.refill[i].set(recovery, surface, 0, 0);
    });
    smoke.bullets?.forEach(({ offset, delta, age, invLengthSq }, i) => {
      this.starts[i].set(offset.x, offset.y, offset.z, age);
      this.deltas[i].set(delta.x, delta.y, delta.z, invLengthSq);
    });
    this.uLightDir.value.copy(key.position).normalize();
    this.uSun.value.copy(key.color).multiplyScalar(key.intensity / Math.PI);
    this.uSky.value.copy(fill.color).multiplyScalar(fill.intensity / Math.PI);
    this.uGround.value.copy(fill.groundColor).multiplyScalar(fill.intensity / Math.PI);
  }
}
