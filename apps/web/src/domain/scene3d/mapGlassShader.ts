/** CS2 1.42.0.1 csgo_glass 0-4, Vulkan transmission path and PC output W (558–612). */
import {
  Fn, clamp, dot, float, max, min, mix, normalize, pow, select, sqrt, vec3, vec4,
} from 'three/tsl';
import type { Node } from 'three/webgpu';

const GLASS_CONFIG = {
  luma: [0.2125, 0.7154, 0.0721] as const,
  dielectricF0: 0.04,
  fresnelExponent: 5.0,
  /** Squared inverse IOR (`(1 / 1.5)^2`) for glass refraction path length. */
  invIorSquared: 4.0 / 9.0,
  minTransmittedCosine: 0.01,
  additiveTintExponent: 1.6,
  minRoughness: 0.04,
  ggxDistributionCap: 453.5,
  ggxMinDenom: 1e-6,
  smithRoughnessScale: 0.125,
  smithVisibilityFactor: 0.25,
  smithMinDenom: 1e-4,
} as const;

const GLASS_LUMA = vec3(...GLASS_CONFIG.luma);

/** Schlick dielectric Fresnel (`F0 = 0.04`) evaluated on the shading normal. */
export const tslGlassFresnel = Fn(([noV]: [Node<'float'>]): Node<'float'> => {
  return mix(
    float(GLASS_CONFIG.dielectricF0),
    float(1.0),
    pow(float(1.0).sub(max(noV, float(0.0))), float(GLASS_CONFIG.fresnelExponent)),
  );
});

/**
 * Computes tinted Snell-path glass transmission RGB and its luminance in `.w`,
 * using the shading normal for Fresnel and the geometric normal for path thickness.
 */
export const tslGlassTransmission = Fn(
  ([tint, noV, geometricNoV, opacity]: [Node<'vec3'>, Node<'float'>, Node<'float'>, Node<'float'>]): Node<'vec4'> => {
    const sin2 = float(1.0).sub(geometricNoV.mul(geometricNoV));
    const transmittedCosine = sqrt(max(float(1.0).sub(float(GLASS_CONFIG.invIorSquared).mul(sin2)), float(0.0)));
    const exponent = float(1.0).div(max(float(GLASS_CONFIG.minTransmittedCosine), transmittedCosine));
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
    return transmitted.mul(opacity).mul(litSurface).mul(pow(max(tint, vec3(0.0)), vec3(GLASS_CONFIG.additiveTintExponent)));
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
  const roughness = max(paneRoughness, float(GLASS_CONFIG.minRoughness));
  const alpha = roughness.mul(roughness);
  const projected = alpha.mul(noH);
  const denom = float(1.0).sub(noH.mul(noH)).add(projected.mul(projected));
  const distribution = min(alpha.div(max(denom, float(GLASS_CONFIG.ggxMinDenom))), float(GLASS_CONFIG.ggxDistributionCap));
  const smith = roughness.add(1.0).mul(roughness.add(1.0)).mul(GLASS_CONFIG.smithRoughnessScale);
  const visibility = float(GLASS_CONFIG.smithVisibilityFactor).div(
    max(mix(max(noL, float(0.0)), float(1.0), smith).mul(mix(max(noV, float(0.0)), float(1.0), smith)), float(GLASS_CONFIG.smithMinDenom)),
  );
  const lobe = sunColor.mul(
    sunVisibility.mul(max(noL, float(0.0))).mul(distribution).mul(distribution).mul(visibility)
      .mul(tslGlassFresnel(dot(view, halfVector))),
  );
  return select(active, lobe, vec3(0.0));
}
