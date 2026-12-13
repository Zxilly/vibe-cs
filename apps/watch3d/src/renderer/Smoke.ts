import {
  BackSide, Color, DirectionalLight, Group, HemisphereLight, MathUtils, Mesh,
  MeshBasicNodeMaterial, SphereGeometry, Vector3,
} from 'three/webgpu';
import {
  Fn, If, Loop, cameraPosition, clamp, dot, exp, float, floor, fract, int,
  length, max, min, mix, modelWorldMatrix, normalize, positionLocal,
  smoothstep, uniform, vec3, vec4,
} from 'three/tsl';
import type { SandboxSmoke } from '../types/sandbox';
import type { MapTransform } from './coords';
import { TEAM } from './Operator';
import { TRANSLUCENT_LAYER } from './quality';

const hash3 = Fn(([pIn]: [any]) => {
  const p = fract(vec3(pIn).mul(0.1031)).toVar();
  p.addAssign(dot(p, p.yzx.add(33.33)));
  return fract(p.x.add(p.y).mul(p.z));
});

const noise3 = Fn(([pIn]: [any]) => {
  const pv = vec3(pIn);
  const i = floor(pv);
  const f = fract(pv).toVar();
  f.assign(f.mul(f).mul(float(3).sub(f.mul(2))));
  const x = vec3(1, 0, 0);
  const y = vec3(0, 1, 0);
  const z = vec3(0, 0, 1);
  return mix(
    mix(mix(hash3(i), hash3(i.add(x)), f.x), mix(hash3(i.add(y)), hash3(i.add(x).add(y)), f.x), f.y),
    mix(mix(hash3(i.add(z)), hash3(i.add(x).add(z)), f.x), mix(hash3(i.add(y).add(z)), hash3(i.add(1)), f.x), f.y),
    f.z,
  );
});

export class Smoke extends Group {
  private readonly tint = new Color();
  private readonly uClock = uniform(0);
  private readonly uOpacity = uniform(0);
  private readonly uDye = uniform(new Color(0xffffff));
  private readonly uSky = uniform(new Color(0x8899aa));
  private readonly uGround = uniform(new Color(0x444444));
  private readonly uSun = uniform(new Color(0xffffff));
  private readonly uLightDir = uniform(new Vector3(0, 1, 0));

  constructor() {
    super();
    const { uClock, uOpacity, uDye, uSky, uGround, uSun, uLightDir } = this;

    const smokeOut = Fn(() => {
      const worldPos = modelWorldMatrix.mul(vec4(positionLocal, 1)).xyz;
      const scaleLen = max(length(modelWorldMatrix.mul(vec4(1, 0, 0, 0)).xyz), float(1e-4));
      const ray = worldPos.sub(cameraPosition).div(scaleLen);
      const rayLen = max(length(ray), float(1e-4));
      const dir = ray.div(rayLen);
      const span = min(rayLen, max(float(0), dot(positionLocal, dir).mul(2)));
      const stepSize = span.div(16);
      const p = positionLocal.sub(dir.mul(span.sub(stepSize.mul(0.5)))).toVar();
      const sum = vec3(0).toVar();
      const transmission = float(1).toVar();

      Loop({ start: int(0), end: int(16), type: 'int', condition: '<' }, () => {
        const q = p.mul(3.5).sub(vec3(0.06, 0.26, 0.09).mul(uClock));
        const detail = noise3(q).mul(0.68).add(noise3(q.mul(2.7).add(uClock.mul(0.19))).mul(0.32));
        const edge = length(p.mul(vec3(1, 1.2, 1))).add(float(0.5).sub(detail).mul(0.55));
        const density = float(1).sub(smoothstep(0.54, 0.98, edge)).mul(detail);
        const absorb = float(1).sub(exp(density.mul(uOpacity).mul(stepSize).mul(-12)));
        const n = normalize(p.add(detail.sub(0.5).mul(0.17)));
        const ambient = mix(uGround, uSky, n.y.mul(0.5).add(0.5));
        const lobe = clamp(dot(n, uLightDir).mul(0.8).add(0.2), 0, 1);
        const lit = ambient.mul(float(1).sub(density.mul(0.5))).add(uSun.mul(lobe).mul(lobe).mul(detail));
        sum.addAssign(lit.mul(transmission).mul(absorb));
        transmission.mulAssign(float(1).sub(absorb));
        p.addAssign(dir.mul(stepSize));
        If(transmission.lessThan(0.01), () => {
          // Remaining steps contribute negligibly.
        });
      });

      const alpha = clamp(float(1).sub(transmission), 0, 1);
      return vec4(sum.mul(uDye), alpha);
    })();

    const material = new MeshBasicNodeMaterial();
    material.side = BackSide;
    material.transparent = true;
    material.premultipliedAlpha = true;
    material.depthWrite = false;
    material.colorNode = smokeOut.rgb;
    material.opacityNode = smokeOut.a;

    const cloud = new Mesh(new SphereGeometry(1, 24, 16), material);
    cloud.position.y = 0.36;
    cloud.layers.set(TRANSLUCENT_LAYER);
    cloud.renderOrder = 2;
    this.add(cloud);
  }

  sync(smoke: SandboxSmoke, transform: MapTransform, time: number,
    key: DirectionalLight, fill: HemisphereLight) {
    transform.source2ToSandbox(smoke.position, this.position);
    this.scale.setScalar(smoke.radius * transform.scale);
    this.uClock.value = time + smoke.startTick / 100;
    this.uOpacity.value = MathUtils.clamp(smoke.opacity, 0, 1);
    this.uDye.value.set(smoke.color ?? 0xffffff);
    if (smoke.team) this.uDye.value.lerp(this.tint.set(TEAM[smoke.team]), 0.13);
    this.uLightDir.value.copy(key.position).normalize();
    this.uSun.value.copy(key.color).multiplyScalar(key.intensity / Math.PI);
    this.uSky.value.copy(fill.color).multiplyScalar(fill.intensity / Math.PI);
    this.uGround.value.copy(fill.groundColor).multiplyScalar(fill.intensity / Math.PI);
  }
}
