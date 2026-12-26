import {
  DirectionalLight, type AnalyticLightNode, type Light,
  type MeshStandardNodeMaterial, type Node, type NodeBuilder, PhysicalLightingModel,
} from 'three/webgpu';
import {
  clamp, cos, cross, dFdx, dFdy, diffuseColor, diffuseContribution, dot, float, materialMetalness,
  materialAO, materialReference, materialRoughness, max, metalness, min, mix, normalView, normalViewGeometry, normalize,
  positionViewDirection, pow, roughness, sin, specularColor, specularColorBlended, specularF90,
  sqrt, uniform, vec3,
} from 'three/tsl';

export interface FinishLighting {
  weaponBias: number | null;
  pearlescence: number;
  sheen: [number, number, number, number] | null;
}

export const sunRoughness = uniform(0);
type DirectLight = Parameters<PhysicalLightingModel['direct']>[0];

// actor_pbr.wgsl::pearlescent_albedo. Saturation is retained only on
// covered paint. Sticker ink and exposed substrate keep their own colour.
function pearl(rgb: Node<'vec3'>, scale: number, mask: Node<'float'>) {
  const peak = max(rgb.r, max(rgb.g, rgb.b));
  const saturation = peak.sub(min(rgb.r, min(rgb.g, rgb.b))).div(max(peak, 1e-6));
  const angle = dot(normalView, positionViewDirection).oneMinus().mul(scale).mul(mask);
  const axis = vec3(1 / Math.sqrt(3)), c = cos(angle);
  const rotated = rgb.mul(c).add(cross(axis, rgb).mul(sin(angle))).add(axis.mul(dot(axis, rgb)).mul(c.oneMinus()));
  const gray = vec3(dot(rgb, vec3(.2125, .7154, .0721)));
  return mask.greaterThan(0).select(mix(gray, rotated, pow(saturation, .125)), rgb);
}

// Share Three's indirect lighting and map probe. Use the actor shader's
// direct GGX/cloth split for both directional lights and muzzle flashes.
class EquipmentLighting extends PhysicalLightingModel {
  private readonly cloth: Node<'float'> | null;

  constructor(cloth: Node<'float'> | null) {
    super();
    this.cloth = cloth;
  }

  override indirect(builder: NodeBuilder) {
    // The exported map has a distant sky but no room cubemaps. Use the
    // local hemisphere's average radiance for the missing broad reflection.
    // Feed it through the same Fresnel, multiscattering and AO as the sky.
    const { radiance, irradiance } = builder.context as { radiance: Node<'vec3'>; irradiance: Node<'vec3'> };
    const room = irradiance.mul(1 / Math.PI);
    radiance.assign(mix(radiance, max(radiance, room), metalness));
    super.indirect(builder);
  }

  override direct(input: DirectLight) {
    const l = input.lightDirection as Node<'vec3'>;
    const h = normalize(l.add(positionViewDirection));
    const nl = max(dot(normalView, l), 0), nv = clamp(dot(normalView, positionViewDirection), 0, 1);
    const nh = dot(normalView, h), lh = max(dot(l, h), 0);
    const light = (input.lightNode as AnalyticLightNode<Light>).light;
    const r = light instanceof DirectionalLight ? max(roughness, sunRoughness) : roughness;
    const a = r.mul(r), nh2 = nh.mul(nh);
    const d = a.div(max(nh2.mul(a.mul(a).sub(1)).add(1), 1e-6));
    const k = r.add(1).pow(2).mul(.125);
    let lobe = d.mul(d).div(mix(nl, 1, k).mul(mix(nv, 1, k)).mul(4));
    if (this.cloth) {
      // The cloth lobe has a grazing maximum, unlike the normal-facing
      // GGX lobe. Blend at textile boundaries with the VPK's per-pixel mask.
      const v = min(nv.add(.001), 1);
      const distribution = a.reciprocal().add(2).mul(pow(max(nh2.oneMinus(), 0), float(.5).div(a)));
      const cloth = distribution.div(nl.add(v).sub(nl.mul(v))).mul(.125).mul(nl);
      lobe = mix(lobe, cloth, this.cloth);
    }
    const f0 = specularColorBlended.rgb;
    const fresnel = mix(f0, vec3(1), pow(max(lh.oneMinus(), 1e-6), 5));
    const boost = f0.mul(roughness.pow(4)).mul(2).mul(nv);
    const tail = (this.cloth ? boost.mul(this.cloth.oneMinus()) : boost).add(1).mul(materialAO);
    const incident = (input.lightColor as Node<'vec3'>).mul(nl).mul(1 / Math.PI);
    (input.reflectedLight.directDiffuse as Node<'vec3'>).addAssign(incident.mul(diffuseContribution));
    (input.reflectedLight.directSpecular as Node<'vec3'>).addAssign(incident.mul(lobe).mul(fresnel).mul(tail));
  }
}

export function equipmentLighting(material: MeshStandardNodeMaterial, surface: FinishLighting) {
  // setupVariants closures aren't part of Three's shader key. Share each
  // variant, but bind the current draw's mask, not the first weapon's.
  const key = material.customProgramCacheKey.bind(material);
  const variant = JSON.stringify([surface.weaponBias, surface.pearlescence, surface.sheen]);
  material.customProgramCacheKey = () => key() + variant;
  const mask = material.aoMap && (materialReference('aoMap', 'texture') as unknown as Node<'vec4'>).a;
  const cloth = surface.sheen ? mask : null;
  const bias = surface.weaponBias;
  const baseMetal = (material.metalnessNode as Node<'float'> | null) ?? materialMetalness;
  material.setupVariants = () => {
    // Source applies the derivative as a floor, not as a second roughness map.
    const dx = dFdx(normalViewGeometry), dy = dFdy(normalViewGeometry);
    const geometric = pow(clamp(max(dot(dx, dx), dot(dy, dy)), 0, 1), .333);
    roughness.assign(max(max(materialRoughness, geometric), .045));
    metalness.assign(baseMetal);
    if (mask && surface.pearlescence) {
      diffuseColor.rgb.assign(pearl(diffuseColor.rgb, surface.pearlescence, mask));
    }
    let dielectric: Node<'vec3'> = vec3(bias == null ? .04 : .02);
    if (cloth && surface.sheen) {
      const [r, g, b, scale] = surface.sheen;
      const sheen = sqrt(max(diffuseColor.rgb, 0)).mul(vec3(r, g, b)).mul(scale);
      dielectric = mix(dielectric, clamp(sheen, 0, 1), cloth);
    }
    specularColor.assign(dielectric);
    specularColorBlended.assign(mix(dielectric, diffuseColor.rgb, metalness));
    specularF90.assign(1);
    const weight = max(metalness.oneMinus(), 0);
    diffuseContribution.assign(diffuseColor.rgb.mul(bias == null ? weight : pow(weight, Math.max(bias, .01))));
  };
  material.setupLightingModel = () => new EquipmentLighting(cloth);
}
