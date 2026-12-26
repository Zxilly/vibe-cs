import {
  type DataTexture, LinearFilter, type MeshStandardNodeMaterial, type Node, SRGBColorSpace, Vector3,
} from 'three/webgpu';
import {
  TBNViewMatrix, abs, clamp, dFdx, dFdy, dot, float, floor, fract, length, materialColor, max, min, mix, normalView,
  normalize, positionViewDirection, pow, reflect, sin, smoothstep, sqrt, texture, uniform, uv, vec2, vec3,
} from 'three/tsl';

type Size = [number, number];
type Rect = [number, number, number, number];
type Atlas = { size: Size; tiles: Rect[] };
type Layer = {
  mask: number; crop: Rect; color: number; levels: [number, number, number]; boost: number;
} & (
  | { kind: 'holo'; factor: number; clamp: boolean }
  | { kind: 'glitter'; normal: number; scale: number; fit: boolean }
);
export type FinishSurface = {
  finish?: { data: Atlas; colors: Atlas; layers: Layer[] } | null;
};

export const stickerSunView = new Vector3(-4, 6, -1).normalize();
const sun = uniform(stickerSunView);
const luma = vec3(.2125, .7154, .0721);

// Match actor_pbr.wgsl's sticker_fit in linear space, before PBR lighting.
function fit(rgb: Node<'vec3'>, [low, exponent, high]: Layer['levels'], boost = 1, inverseFactor = 0) {
  const light = dot(clamp(rgb.mul(boost), 0, 1), luma);
  const hue = normalize(max(rgb, .0003)).mul(1.06);
  const brightness = pow(max(rgb.r, max(rgb.g, rgb.b)).mul(boost), exponent);
  const minimum = hue.mul(low * 1.732).div(max(length(hue).mul(dot(hue, luma)), 1e-6));
  const base = max(minimum, hue.mul(mix(low, high, clamp(brightness, 0, 1))));
  const boosted = mix(base, min(base.add(light.mul(boost)), high), Math.max(0, boost - 1) * inverseFactor);
  return mix(vec3(low), boosted, sqrt(smoothstep(.0003, Math.max(low, .0004), light)));
}

function glint(sample: Node<'vec4'>) {
  const x = sample.r.add(sample.g).sub(256 / 255);
  const y = sample.g.sub(sample.r);
  const n = normalize((TBNViewMatrix as Node<'mat3'>).mul(vec3(x, y, abs(x).add(abs(y)).oneMinus())));
  const wave = sin(reflect(positionViewDirection, n).mul(12));
  const peak = max(wave.sub(.99), 0).mul(100);
  const dark = pow(dot(clamp(wave.negate(), 0, 1), luma), 4);
  const mid = dot(clamp(vec3(.15).sub(wave), 0, 1), luma).mul(.25);
  return peak.add(pow(peak.yzx, 4)).mul(3).add(dark).add(mid).mul(sample.a);
}

function sampler(atlas: Atlas, map: DataTexture) {
  // Clamp to each rectangle's texel centres. Mips of the packed atlas would
  // bleed into adjacent stickers. The projection has a clear one-pixel rim.
  map.minFilter = map.magFilter = LinearFilter;
  map.anisotropy = 1;
  map.generateMipmaps = false;
  const node = texture(map);
  return (index: number, coords: Node<'vec2'>, point = false) => {
    const [left, top, width, height] = atlas.tiles[index];
    const local = coords.mul(vec2(width, height));
    const center = point ? floor(local).add(.5) : local;
    const texel = clamp(center, vec2(.5), vec2(width - .5, height - .5)).add(vec2(left, top));
    return node.sample(texel.div(vec2(...atlas.size))).level(float(0));
  };
}

export function finishMaterial({ finish }: FinishSurface, read: (size: Size | null) => DataTexture | null,
  material: MeshStandardNodeMaterial) {
  if (!finish) return material;
  const data = read(finish.data.size)!;
  const colors = read(finish.colors.size)!;
  colors.colorSpace = SRGBColorSpace;
  // disposeTree finds textures via the material's own enumerable fields.
  Object.assign(material, { stickerData: data, stickerColors: colors });
  const maskAt = sampler(finish.data, data);
  const colorAt = sampler(finish.colors, colors);
  let holo: Node<'vec3'> | undefined;
  let glitter: Node<'vec3'> | undefined;
  // Integrate the projected colour and its coverage before unpremultiplying.
  // Take two taps along the major axis of the half-pixel native footprint.
  // Differentiate before fract() so UV seams don't cover the whole sheet.
  const dx = dFdx(uv()), dy = dFdy(uv());
  const axis = dot(dx, dx).greaterThan(dot(dy, dy)).select(dx, dy);
  for (const layer of finish.layers) {
    const [left, top, width, height] = layer.crop;
    const [, , w, h] = finish.data.tiles[layer.mask];
    const local = fract(uv()).mul(vec2(width, height)).sub(vec2(left, top)).div(vec2(w, h));
    const step = axis.mul(vec2(width / w, height / h)).mul(.125);
    const mask = maskAt(layer.mask, local.sub(step)).add(maskAt(layer.mask, local.add(step))).mul(.5);
    if (layer.kind === 'holo') {
      const point = maskAt(layer.mask, local, true);
      const weight = point.r.greaterThan(0).select(point.a.div(max(point.r, 1e-6)), 1);
      const projection = mix(point.rgb, mask.rgb, weight);
      const st = projection.gb.div(max(projection.r, 1e-6));
      const shift = dot(positionViewDirection, normalView).add(dot(positionViewDirection, sun));
      // Spectrum X is periodic. Filter across the tile's own seam instead
      // of clamping a half texel or blending into a neighbouring sticker.
      const u = fract(st.x.add(shift)), v = layer.clamp ? st.y : fract(st.y);
      const center = colorAt(layer.color, vec2(u, v));
      const opposite = colorAt(layer.color, vec2(u.oneMinus(), v));
      const gap = min(u, u.oneMinus()).mul(finish.colors.tiles[layer.color][2]);
      const color = mix(center, opposite, max(float(.5).sub(gap), 0));
      const inverse = Math.abs(layer.factor) > 1e-6 ? 1 / layer.factor : 0;
      const spectrum = clamp(fit(color.rgb, layer.levels, layer.boost, inverse), 0, 1).mul(projection.r);
      holo = holo ? holo.add(spectrum) : spectrum;
    } else {
      const st = mask.gb.div(max(mask.r, 1e-6));
      const first = maskAt(layer.normal, fract(st.mul(layer.scale)), true);
      const second = maskAt(layer.normal, fract(st.add(.5).mul(layer.scale)));
      const color = colorAt(layer.color, st).rgb;
      const rgb = layer.fit ? fit(color, layer.levels) : color;
      const flakes = max(glint(first), glint(second)).mul(rgb).mul(layer.boost).mul(mask.r);
      glitter = glitter ? glitter.add(flakes) : flakes;
    }
  }
  // NativeActorMaterial only projects stickers on opaque weapon surfaces.
  if (holo) material.colorNode = materialColor.rgb.add(holo);
  if (glitter) material.emissiveNode = glitter;
  return material;
}
