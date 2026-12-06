/** CS2 1.42.0.1 csgo_glass 0-4, Vulkan transmission path and PC output W (558–612). */
import {
  Fn, clamp, dot, float, max, min, mix, normalize, pow, select, sqrt, vec3, vec4,
} from 'three/tsl';
import type { Node } from 'three/webgpu';

const GLASS_LUMA = vec3(0.2125, 0.7154, 0.0721);

/** Schlick dielectric Fresnel (`F0 = 0.04`) evaluated on the shading normal. */
export const tslGlassFresnel = Fn(([noV]: [Node<'float'>]): Node<'float'> => {
  return mix(float(0.04), float(1.0), pow(float(1.0).sub(max(noV, float(0.0))), float(5.0)));
});

/**
 * Computes tinted Snell-path glass transmission RGB and its luminance in `.w`,
 * using the shading normal for Fresnel and the geometric normal for path thickness.
 */
export const tslGlassTransmission = Fn(
  ([tint, noV, geometricNoV, opacity]: [Node<'vec3'>, Node<'float'>, Node<'float'>, Node<'float'>]): Node<'vec4'> => {
    const sin2 = float(1.0).sub(geometricNoV.mul(geometricNoV));
    const transmittedCosine = sqrt(max(float(1.0).sub(float(4.0 / 9.0).mul(sin2)), float(0.0)));
    const exponent = float(1.0).div(max(float(0.01), transmittedCosine));
    const transmitted = float(1.0)
      .sub(tslGlassFresnel(noV))
      .mul(pow(max(tint, vec3(0.0)), vec3(exponent)))
      .mul(float(1.0).sub(opacity));
    return vec4(transmitted, dot(GLASS_LUMA, transmitted));
  },
);

/** Separate additive tint path for lit surface dust over transmissive glass. */
export const tslGlassAdditiveTint = Fn(
  ([tint, transmitted, opacity, litSurface]: [Node<'vec3'>, Node<'vec3'>, Node<'float'>, Node<'vec3'>]): Node<'vec3'> => {
    return transmitted.mul(opacity).mul(litSurface).mul(pow(max(tint, vec3(0.0)), vec3(1.6)));
  },
);

/** Direct GGX sun specular lobe for rough or smooth glass panes. */
export function tslGlassSunReflection(
  n: Node<'vec3'>,
  view: Node<'vec3'>,
  noV: Node<'float'>,
  paneRoughness: Node<'float'>,
  sunDirection: Node<'vec3'>,
  sunColor: Node<'vec3'>,
  sunVisibility: Node<'float'>,
): Node<'vec3'> {
  const noL = dot(n, sunDirection);
  const active = noL.greaterThan(0.0).and(noV.greaterThan(0.0)).and(sunVisibility.greaterThan(0.0));
  const halfVector = normalize(sunDirection.add(view));
  const noH = clamp(dot(n, halfVector), 0.0, 1.0);
  const roughness = max(paneRoughness, float(0.04));
  const alpha = roughness.mul(roughness);
  const projected = alpha.mul(noH);
  const denom = float(1.0).sub(noH.mul(noH)).add(projected.mul(projected));
  const distribution = min(alpha.div(max(denom, float(1e-6))), float(453.5));
  const smith = roughness.add(1.0).mul(roughness.add(1.0)).mul(0.125);
  const visibility = float(0.25).div(max(mix(max(noL, float(0.0)), float(1.0), smith).mul(mix(max(noV, float(0.0)), float(1.0), smith)), float(1e-4)));
  const lobe = sunColor.mul(
    sunVisibility.mul(max(noL, float(0.0))).mul(distribution).mul(distribution).mul(visibility)
      .mul(tslGlassFresnel(dot(view, halfVector))),
  );
  return select(active, lobe, vec3(0.0));
}
