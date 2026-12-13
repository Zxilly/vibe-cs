import {
  BackSide, Color, DirectionalLight, Group, HemisphereLight, MathUtils, Mesh, ShaderMaterial,
  SphereGeometry, Vector3,
} from 'three';
import type { SandboxSmoke } from '../types/sandbox';
import type { MapTransform } from './coords';
import { TEAM } from './Operator';
import { TRANSLUCENT_LAYER } from './quality';

// The replay carries a center and radius, not the native density atlas. March
// a turbulent field in radius units, keeping the sun and ambient in world axes.
const fragmentShader = `
  uniform vec3 sky, ground, sun, lightDir, dye;
  uniform mat4 projectionMatrix;
  uniform float clock, opacity;
  varying vec3 exitPoint, ray;
  varying vec4 exitClip;

  float hash(vec3 p) {
    p = fract(p * .1031);
    p += dot(p, p.yzx + 33.33);
    return fract((p.x + p.y) * p.z);
  }
  float noise(vec3 p) {
    vec3 i = floor(p), f = fract(p);
    f = f * f * (3. - 2. * f);
    vec3 x = vec3(1,0,0), y = x.zxy, z = x.yzx;
    return mix(mix(mix(hash(i), hash(i+x), f.x), mix(hash(i+y), hash(i+x+y), f.x), f.y),
               mix(mix(hash(i+z), hash(i+x+z), f.x), mix(hash(i+y+z), hash(i+1.), f.x), f.y), f.z);
  }
  void main() {
    vec3 dir = normalize(ray);
    // Rasterize the far surface so free cameras inside the volume see smoke.
    // Depth-test at the entry, not the far surface buried below the floor.
    float span = min(length(ray), max(0., 2. * dot(exitPoint, dir)));
    float ratio = 1. - span / length(ray);
    gl_FragDepth = ratio > 0. ? max(0., .5 + .5 *
      mix(projectionMatrix[3].z, exitClip.z, ratio) / (exitClip.w * ratio)) : 0.;
    float stepSize = span / 20.;
    vec3 p = exitPoint - dir * (span - stepSize * .5);
    vec3 sum = vec3(0.);
    float transmission = 1.;
    for (int i = 0; i < 20; ++i) {
      vec3 q = p * 3.5 - vec3(.06, .26, .09) * clock;
      float detail = noise(q) * .68 + noise(q * 2.7 + clock * .19) * .32;
      float edge = length(p * vec3(1., 1.2, 1.)) + .55 * (.5 - detail);
      float density = (1. - smoothstep(.54, .98, edge)) * detail;
      float absorb = 1. - exp(-density * opacity * stepSize * 12.);
      vec3 n = normalize(p + .17 * (detail - .5));
      vec3 ambient = mix(ground, sky, .5 + .5 * n.y);
      // smoke_ray.wgsl: squared sun lobe, front-to-back accumulation, opaque stop.
      float lobe = clamp(dot(n, lightDir) * .8 + .2, 0., 1.);
      vec3 lit = ambient * (1. - .5 * density) + sun * lobe * lobe * detail;
      sum += transmission * absorb * lit;
      transmission *= 1. - absorb;
      if (transmission < .005) break;
      p += dir * stepSize;
    }
    gl_FragColor = vec4(sum * dye, 1. - transmission);
  }`;

export class Smoke extends Group {
  private readonly tint = new Color();
  private readonly u = {
    clock: { value: 0 }, opacity: { value: 0 }, dye: { value: new Color() },
    sky: { value: new Color() }, ground: { value: new Color() },
    sun: { value: new Color() }, lightDir: { value: new Vector3() },
  };

  constructor() {
    super();
    const cloud = new Mesh(new SphereGeometry(1, 32, 20), new ShaderMaterial({
      side: BackSide, transparent: true, premultipliedAlpha: true, depthWrite: false, uniforms: this.u,
      vertexShader: `
        varying vec3 exitPoint, ray;
        varying vec4 exitClip;
        void main() {
          exitPoint = position;
          vec4 world = modelMatrix * vec4(position, 1.);
          ray = (world.xyz - cameraPosition) / length(modelMatrix[0].xyz);
          exitClip = projectionMatrix * viewMatrix * world;
          gl_Position = exitClip;
        }`, fragmentShader,
    }));
    cloud.position.y = .36;
    cloud.layers.set(TRANSLUCENT_LAYER);
    cloud.renderOrder = 2;
    this.add(cloud);
  }

  sync(smoke: SandboxSmoke, transform: MapTransform, time: number,
    key: DirectionalLight, fill: HemisphereLight) {
    transform.source2ToSandbox(smoke.position, this.position);
    this.scale.setScalar(smoke.radius * transform.scale);
    const u = this.u;
    u.clock.value = time + smoke.startTick / 100;
    u.opacity.value = MathUtils.clamp(smoke.opacity, 0, 1);
    u.dye.value.set(smoke.color ?? 0xffffff);
    if (smoke.team) u.dye.value.lerp(this.tint.set(TEAM[smoke.team]), .13);
    u.lightDir.value.copy(key.position).normalize();
    u.sun.value.copy(key.color).multiplyScalar(key.intensity / Math.PI);
    u.sky.value.copy(fill.color).multiplyScalar(fill.intensity / Math.PI);
    u.ground.value.copy(fill.groundColor).multiplyScalar(fill.intensity / Math.PI);
  }
}
