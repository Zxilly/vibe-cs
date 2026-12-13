import {
  Color, DoubleSide, Matrix4, MeshBasicMaterial, Vector3, Vector4, WebGLRenderTarget,
  type Scene, type Texture, type WebGLRenderer,
} from 'three';
import type { FogLayer } from '../types/sandbox';
import type { CameraRig } from './CameraRig';
import type { MapSandbox } from './MapSandbox';
import { TEAM, TEAM_LAYER } from './Operator';

function fogLayer() {
  return { distance: new Vector4(), height: new Vector4(), color: new Vector3() };
}

// map_lighting_gpu/local_lights.rs: the authored height band can run in either direction.
function pack(layer: ReturnType<typeof fogLayer>, fog?: FogLayer | null) {
  layer.distance.setScalar(0);
  if (!fog?.enabled) return;
  const span = Math.max(.001, fog.end - fog.start);
  layer.distance.set(-fog.start / span, 1 / span, fog.max_opacity, Math.max(.0001, fog.exponent));
  const [start, end, exponent] = fog.height ?? [0, 0, 0];
  const h = end - start;
  if (Math.abs(h) < .00001 || exponent <= 0) layer.height.set(0, 0, 0, fog.lod);
  else layer.height.set(end / h, -1 / h, exponent, fog.lod);
  layer.color.fromArray(fog.color);
}

export class MapResolve {
  readonly mask = new WebGLRenderTarget(1, 1);
  readonly glow = new WebGLRenderTarget(1, 1, { depthBuffer: false });
  readonly temp = new WebGLRenderTarget(1, 1, { depthBuffer: false });
  private readonly proxy = new MeshBasicMaterial({ side: DoubleSide });
  private readonly clear = new Color();
  readonly uniforms = {
    depth: { value: null as Texture | null }, mask: { value: null as Texture | null },
    glow: { value: null as Texture | null }, outlines: { value: false },
    gradient: { value: fogLayer() }, cube: { value: fogLayer() },
    sky: { value: null as Texture | null }, turns: { value: 0 },
    sourceEye: { value: new Vector3() }, sourceFromClip: { value: new Matrix4() },
    boxMin: { value: new Vector3() }, boxMax: { value: new Vector3() },
  };

  constructor(private rig: CameraRig, private map: MapSandbox, private actors: Scene) {
    this.proxy.onBeforeCompile = shader => {
      shader.uniforms.sceneDepth = this.uniforms.depth;
      shader.fragmentShader = 'uniform highp sampler2D sceneDepth;\n' + shader.fragmentShader.replace(
        '#include <opaque_fragment>', `
          if (gl_FragCoord.z > texelFetch(sceneDepth, ivec2(gl_FragCoord.xy), 0).r + 1.e-7) discard;
          #include <opaque_fragment>`);
    };
  }

  setLighting() {
    const fog = this.map.lighting?.fog;
    const u = this.uniforms;
    pack(u.gradient.value, fog?.gradient);
    pack(u.cube.value, fog?.cubemap);
    u.turns.value = fog?.skyTurns ?? 0;
    u.boxMin.value.copy(this.map.mapTransform.bounds.min);
    u.boxMax.value.copy(this.map.mapTransform.bounds.max);
  }

  prepare(renderer: WebGLRenderer, outlines: boolean, width: number, height: number) {
    const { camera } = this.rig;
    const u = this.uniforms;
    u.sky.value = this.map.effects.sky;
    const inverse = u.sourceFromClip.value.copy(this.map.mapTransform.mapMatrix).invert();
    u.sourceEye.value.copy(camera.position).applyMatrix4(inverse);
    inverse.multiply(camera.matrixWorld).multiply(camera.projectionMatrixInverse);
    u.outlines.value = outlines;
    u.mask.value = outlines ? this.mask.texture : null;
    u.glow.value = outlines ? this.glow.texture : null;
    if (!outlines) return;
    this.mask.setSize(width, height);
    for (const target of [this.temp, this.glow]) target.setSize(Math.ceil(width / 2), Math.ceil(height / 2));
    const layers = camera.layers.mask;
    const alpha = renderer.getClearAlpha();
    renderer.getClearColor(this.clear);
    renderer.setRenderTarget(this.mask);
    renderer.setClearColor(0, 0);
    renderer.clear();
    renderer.setClearColor(this.clear, alpha);
    this.actors.overrideMaterial = this.proxy;
    for (const team of ['CT', 'T'] as const) {
      camera.layers.set(TEAM_LAYER[team]);
      this.proxy.color.set(TEAM[team]);
      renderer.render(this.actors, camera);
    }
    camera.layers.mask = layers;
    this.actors.overrideMaterial = null;
  }

  dispose() {
    this.proxy.dispose();
    this.mask.dispose();
    this.temp.dispose();
    this.glow.dispose();
  }
}

// outline_glows.wgsl: separated five-tap Gaussian over the team color mask.
export const glowBlur = `
  varying vec2 vUv;
  uniform sampler2D inputBuffer;
  uniform vec2 axis;
  void main() {
    vec2 d = axis / vec2(textureSize(inputBuffer, 0));
    gl_FragColor = .39905 * texture2D(inputBuffer, vUv)
      + .296042 * (texture2D(inputBuffer, vUv - 1.182425*d) + texture2D(inputBuffer, vUv + 1.182425*d))
      + .004433 * (texture2D(inputBuffer, vUv - 3.*d) + texture2D(inputBuffer, vUv + 3.*d));
  }`;

export const resolveShader = `
  varying vec2 vUv;
  uniform highp sampler2D depth, inputBuffer, mask, glow, sky;
  uniform bool outlines;
  uniform mat4 sourceFromClip;
  uniform vec3 sourceEye, boxMin, boxMax;
  uniform float turns;
  struct Layer { vec4 distance; vec4 height; vec3 color; };
  uniform Layer gradient, cube;

  float amount(Layer l, float dist, float z) {
    float h = l.height.z > 0. ? pow(clamp(l.height.x + l.height.y*z, 0., 1.), l.height.z) : 1.;
    return pow(clamp(l.distance.x + l.distance.y*dist, 0., 1.), max(l.distance.w, .0001)) * h;
  }

  // volumetric_fog.wgsl and map_full.wgsl. Clip the ray to the map volume:
  // the studio between the spectator and the miniature contains no map fog.
  vec3 atmosphere(vec3 rgb, float z) {
    vec4 h = sourceFromClip * vec4(vUv * 2. - 1., z * 2. - 1., 1.);
    vec3 world = h.xyz / h.w;
    vec3 ray = world - sourceEye;
    vec3 dir = normalize(ray);
    vec3 exitDist = mix(world - boxMin, boxMax - world, step(vec3(0.), -dir)) / max(abs(dir), vec3(1.e-6));
    float dist = max(0., min(length(ray), min(exitDist.x, min(exitDist.y, exitDist.z))));
    float g = amount(gradient, dist, world.z) * gradient.distance.z;
    float raw = amount(cube, dist, world.z);
    float lod = log2(float(textureSize(sky, 0).x)) * clamp(1. - raw * cube.height.w, 0., 1.);
    vec2 uv = vec2(fract(.5 + atan(-dir.y, dir.x) / 6.2831853 - turns), .5 + asin(clamp(dir.z,-1.,1.)) / 3.14159265);
    vec3 scatter = textureLod(sky, uv, lod).rgb * cube.color;
    return mix(mix(rgb, gradient.color, g), scatter, raw * cube.distance.z);
  }

  // player_visibility.wgsl: 4x4 foreground/background contrast and inner edge.
  const float offsets[4] = float[4](-3.5, -1.5, 1.5, 2.5);
  const float weights[16] = float[16](
    .022816624,.048371244,.048371244,.022816624, .048371244,.09948048,.13044089,.07933165,
    .048371244,.09948048,.13044089,.07933165, .022816624,.048371244,.048371244,.022816624);
  vec3 visibility(vec3 center) {
    vec4 halo = texture2D(glow, vUv);
    vec4 team = texture2D(mask, vUv);
    if (halo.a == 0. && team.a == 0.) return center;
    vec2 d = vec2(1., -1.) / vec2(textureSize(mask, 0));
    vec3 fg = vec3(0.), bg = vec3(0.);
    float count = 0., weight = 0.;
    for (int i = 0; i < 16; i++) {
      vec2 uv = vUv + d * vec2(offsets[i/4], offsets[i%4]);
      float player = step(.00001, textureLod(mask, uv, 0.).a);
      vec3 rgb = textureLod(inputBuffer, uv, 0.).rgb;
      fg += rgb * player;
      bg += rgb * (1. - player);
      count += player;
      weight += weights[i] * player;
    }
    fg /= max(1., count);
    bg /= max(1., 16. - count);
    if (team.a > 0.) {
      float edge = min(min(textureLod(mask,vUv+vec2(d.x,0.),0.).a, textureLod(mask,vUv-vec2(d.x,0.),0.).a),
                       min(textureLod(mask,vUv+vec2(0.,d.y),0.).a, textureLod(mask,vUv-vec2(0.,d.y),0.).a));
      return edge < .5 ? max(vec3(0.), center + .8 * .25 * (fg - bg + team.rgb)) : center;
    }
    vec3 luma = vec3(.2125, .7154, .0721);
    float b = dot(bg, luma), f = dot(fg, luma), diff = b - f;
    float falloff = pow(1. - clamp(abs(diff) * (1. - smoothstep(.25, .7, b*f)), 0., 1.), 8.);
    vec3 boost = normalize(max(bg, vec3(.001))) * max(0., b + max(0., diff*4.) + min(0., diff*2.));
    return mix(center, boost, weight*weight*falloff*.8) + halo.rgb * .8;
  }
  void main() {
    vec4 scene = texture2D(inputBuffer, vUv);
    float z = texture2D(depth, vUv).r;
    if (scene.a > 0. && z < 1.) {
      if (outlines) scene.rgb = visibility(scene.rgb);
      scene.rgb = atmosphere(scene.rgb / scene.a, z) * scene.a;
    }
    gl_FragColor = scene;
  }`;
