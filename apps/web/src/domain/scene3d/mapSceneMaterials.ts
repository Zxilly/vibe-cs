/** One material per batch: which defines its shader takes, and the uniforms behind them. */
import {
  AdditiveBlending, CustomBlending, DoubleSide, DstColorFactor, FrontSide, MeshBasicMaterial, OneFactor, OneMinusSrcAlphaFactor,
  SrcColorFactor, Vector2, Vector3, Vector4, ZeroFactor,
  type IUniform, type Material, type Plane, type Texture,
} from 'three';

import type { MapScene } from '../../data/mapSceneBinary';
import { IDENTITY_AFFINE, type MapAffine, type Pair } from '../../data/vmsc/fields';
import type { MapBatch } from '../../data/vmsc/geometry';
import type { MapFogMode, MapMaterial } from '../../data/vmsc/materials';
import { blendDefines, blendUniforms } from './mapSceneLayerBlends';
import { lightDefines } from './mapSceneLight';
import { baseUvTransform, scrollOffset } from './mapSceneMath';
import { patchSurfaceShader } from './mapSceneShaders';
import type { MapCube } from '../../data/vmsc/sky';
import { waterDefines, waterReflection, waterUniforms } from './mapSceneWater';

export type Uniforms = Record<string, IUniform>;
/** A shader's defines, in the order Three keys its program by. */
export type Defines = Record<string, string | number>;

/** What the surfaces of one pass (the map, or its 3D skybox) are drawn with. */
export interface SurfacePass {
  readonly textures: MapScene['textures'];
  readonly materials: MapScene['materials'];
  /** This renderer's upload of a scene texture. */
  texture(index: number, srgb: boolean): Texture;
  readonly white: Texture;
  readonly fullMask: Texture;
  /** Sun, lightmap, sky cube and fog uniforms, shared by every material of the pass. */
  readonly uniforms: Uniforms;
  /** There is a sky cube to reflect. */
  readonly reflective: boolean;
  readonly cubes: readonly MapCube[];
  /** This renderer's upload of a scene cube. */
  cube(index: number): Texture;
  /** The cutaway; one that never cuts for the 3D skybox, whose surfaces then share the map's programs. */
  readonly clipping: Plane[];
  readonly grid: { readonly origin: readonly number[]; readonly step: readonly number[] };
  /** World units per Source unit: one, but the sky camera's scale in the 3D skybox. */
  readonly worldScale: number;
  readonly sky: boolean;
  /** The defines of the scene's lights shaded at run time (mapSceneLight createSceneLights); empty without any. */
  readonly lights: Defines;
  /**
   * The scene's shader variants, numbered from 1 in batch order; Three links one program per variant of the opaque
   * surfaces it sorts (the render check asserts it). A blended two-sided surface is drawn as a back and a front pass.
   */
  readonly programs: Map<string, number>;
}

export interface SurfaceMaterial {
  readonly material: MeshBasicMaterial;
  /** Present where the surface moves. */
  readonly setTime: ((seconds: number) => void) | null;
}

/** The shader's MAP_FOG_* numbers (mapSceneShaders FRAGMENT_PARS). */
const FOG_MODE: Readonly<Record<MapFogMode, number>> = { tint: 0, fade: 1, mod2x: 2, premixed: 3, glass: 4 };

/** The surface's shader variant for the opaque sort (Scene3DRenderer); 0 for a material that is not a surface. */
export const surfaceProgram = (material: Material): number => (material.userData['program'] as number | undefined) ?? 0;

export const isBlended = ({ alpha }: MapMaterial): boolean => alpha !== 'opaque' && alpha !== 'cutout';

/** The optional vertex streams a material's shader reads; a batch without one gets a stand-in. */
export interface SurfaceStreams {
  /** `mapPaint`: water and layer blend weights. */
  readonly paint: boolean;
  /** `mapUv2`. */
  readonly secondUv: boolean;
  /** `mapColor`: a height blend's painted colour. */
  readonly color: boolean;
  /** No stream: the layer blends transform the base coordinates per layer. */
  readonly layerUvs: boolean;
}

export function surfaceStreams({ blend, water }: MapMaterial): SurfaceStreams {
  const kind = blend?.kind;
  return {
    // One height layer alone is coloured but not weighted.
    paint: water !== null || (blend?.kind === 'height' && blend.layers.length > 1) || kind === 'mask',
    secondUv: kind === 'height' || kind === 'decal',
    color: kind === 'height',
    layerUvs: kind === 'height' || kind === 'mask',
  };
}

/**
 * An opaque surface fades by its vertex alpha, which only a batch with a faded vertex needs: the discard costs
 * every other surface its early depth test. A height blend keeps the stored alpha, which is not a fade there.
 */
export function fades({ tints }: MapBatch, { alpha, blend, water }: MapMaterial): boolean {
  return alpha === 'opaque' && blend?.kind !== 'height' && water === null && tints !== null
    && tints.some((value, index) => index % 4 === 3 && value < 255);
}

export function createSurfaceMaterial(batch: MapBatch, pass: SurfacePass, gridDiagonal: number): SurfaceMaterial {
  const data = pass.materials[batch.material]!;
  const { alpha, blend, water, selfIllum, transmissive } = data;
  const streams = surfaceStreams(data);
  const blended = isBlended(data);
  // Three draws every opaque mesh before the first transparent one, whatever
  // their renderOrder. All overlays go in the transparent list, so that one
  // renderOrder sequence layers blended and depth-writing decals alike.
  const solidOverlay = batch.overlay && !blended;

  // A mod2x texel is a factor around its 0.5 midpoint, not a colour.
  const colour = data.texture === null ? pass.white : pass.texture(data.texture, alpha !== 'mod2x');
  const material = new MeshBasicMaterial({
    map: colour,
    side: data.twoSided ? DoubleSide : FrontSide,
    clippingPlanes: pass.clipping,
    transparent: blended || batch.overlay,
    // Nothing to sort between the faces of a surface that writes depth.
    forceSinglePass: solidOverlay,
    depthWrite: data.depthWrite,
    depthTest: data.depthTest,
    opacity: blended ? data.opacity : 1,
    alphaTest: alpha === 'cutout' ? data.alphaCutoff : 0,
    // As CS2 does under MSAA (VRF RenderMaterial.cs); see FRAGMENT_ALPHA_TEST.
    alphaToCoverage: alpha === 'cutout',
    polygonOffset: batch.overlay,
    polygonOffsetFactor: -1,
    polygonOffsetUnits: -4,
  });
  // Linear light blends as in VRF's RenderMaterial.cs: additive (SrcAlpha, One), the modulations (DstColor, Zero)
  // and (DstColor, SrcColor), which doubles.
  if (alpha === 'additive') material.blending = AdditiveBlending;
  if (alpha === 'multiply' || alpha === 'mod2x' || solidOverlay || water !== null) {
    material.blending = CustomBlending;
    // A depth-writing overlay replaces the colour although it is listed as transparent; water is premultiplied.
    material.blendSrc = solidOverlay || water !== null ? OneFactor : DstColorFactor;
    material.blendDst = water !== null ? OneMinusSrcAlphaFactor : alpha === 'mod2x' ? SrcColorFactor : ZeroFactor;
  }

  const debris = water !== null && water.debris !== null && !pass.sky;
  const reflection = water === null ? null : waterReflection(water, pass);
  const defines: Defines = {
    ...lightDefines(batch, pass.lights),
    ...(data.unlit ? {} : { MAP_VERTEX_NORMAL: '' }),
    ...(alpha === 'multiply' || alpha === 'mod2x' ? { MAP_MODULATE: alpha === 'mod2x' ? '0.5' : '1.0' } : {}),
    ...blendDefines(blend, streams.layerUvs),
    ...(streams.secondUv ? { MAP_SECOND_UV: '' } : {}),
    ...(water === null ? {} : waterDefines(debris, reflection!)),
    ...(streams.paint ? { MAP_PAINT: '' } : {}),
    ...(data.projected ? { MAP_PROJECTED: '', MAP_BIPLANAR: '' } : {}),
    ...(data.tintMaskLayers ? { MAP_LAYER_TINTS: '' } : {}),
    ...(fades(batch, data) ? { MAP_VERTEX_FADE: '' } : {}),
  };

  // Layer blends transform the raw coordinates themselves.
  const base = streams.layerUvs ? { uv: IDENTITY_AFFINE, scroll: data.scroll, animation: null } : data;
  const top = data.texture === null ? undefined : pass.textures[data.texture]!.mips[0]!;
  const size: Pair = [top?.width ?? 1, top?.height ?? 1];
  const uvRowU = new Vector3();
  const uvRowV = new Vector3();
  const setRows = ([a, b, tx, c, d, ty]: MapAffine) => {
    uvRowU.set(a, b, tx);
    uvRowV.set(c, d, ty);
  };
  setRows(baseUvTransform(batch.uvOrigin, batch.uvStep, base, size, 0));
  const waves = water === null ? null : waterUniforms(water, debris, reflection!, pass);
  const illumOffset = new Vector2();
  const uniforms: Uniforms = {
    ...pass.uniforms,
    uvRowU: { value: uvRowU },
    uvRowV: { value: uvRowV },
    // Source positions, which projections and seam bevels read.
    gridOrigin: { value: pass.grid.origin },
    gridStep: { value: pass.grid.step },
    projectedScale: { value: [data.uv[0], data.uv[4]] },
    // Not the default (0, 0, 0, 1), whose last part would move an absent set to (0, 1).
    uv2Transform: { value: batch.uvs2 === null ? new Vector4(0, 0, 0, 0) : new Vector4(...batch.uvs2.step, ...batch.uvs2.origin) },
    tintMask: { value: data.tintMask === null ? pass.fullMask : pass.texture(data.tintMask, false) },
    tintCoverage: { value: blended ? 1 : 0 },
    // An overlay lies on its surface, but the two are snapped to the position
    // grid separately and can end up a grid diagonal apart: more than polygon
    // offset covers face-on. Blended overlays also clear the depth-writing ones.
    depthLift: { value: batch.overlay ? gridDiagonal * (blended ? 2 : 1) : 0 },
    colorBoost: { value: data.colorBoost },
    // Uniforms, not defines: a program fewer for each. Every material sets each uniform its program reads.
    keepBackNormals: { value: data.keepBackNormals },
    lightmapped: { value: batch.lightmapUvs !== null },
    fogMode: { value: FOG_MODE[data.fog] },
    transmissive: { value: transmissive !== null },
    transmissiveMapped: { value: transmissive?.texture != null },
    transmissiveMap: { value: transmissive?.texture == null ? pass.white : pass.texture(transmissive.texture, true) },
    transmissiveAdjusted: { value: transmissive?.colorAdjust != null },
    transmissiveAdjust: { value: transmissive?.colorAdjust == null ? new Float32Array(12) : new Float32Array(transmissive.colorAdjust) },
    backLit: { value: batch.backLight !== null },
    selfIlluminated: { value: selfIllum !== null },
    selfIllumMask: { value: selfIllum === null ? pass.white : pass.texture(selfIllum.mask, true) },
    selfIllumScale: { value: new Vector3(...selfIllum?.scale ?? [0, 0, 0]) },
    selfIllumAlbedo: { value: selfIllum?.albedoFactor ?? 0 },
    selfIllumOffset: { value: illumOffset },
    colorAdjusted: { value: data.colorAdjust !== null },
    colorAdjust: { value: data.colorAdjust === null ? new Float32Array(12) : new Float32Array(data.colorAdjust) },
    colorAdjustClamped: { value: data.colorAdjustClamped },
    ...blendUniforms(blend, pass),
    ...waves?.uniforms,
  };
  const moves = base.animation !== null || base.scroll[0] !== 0 || base.scroll[1] !== 0;
  const glows = selfIllum !== null && (selfIllum.scroll[0] !== 0 || selfIllum.scroll[1] !== 0);
  let setTime: SurfaceMaterial['setTime'] = waves?.setTime ?? null;
  if (setTime === null && (moves || glows)) {
    setTime = (seconds) => {
      if (moves) setRows(baseUvTransform(batch.uvOrigin, batch.uvStep, base, size, seconds));
      // The mask scrolls on top of the colour coordinates (VRF ScrollTexCoord).
      if (glows) illumOffset.set(...scrollOffset(selfIllum.scroll, seconds));
    };
  }
  setTime?.(0);

  material.defines = defines;
  material.onBeforeCompile = (shader) => {
    Object.assign(shader.uniforms, uniforms);
    patchSurfaceShader(shader);
  };
  // One source; the defines, which Three keys programs by, select the variant.
  // Without a stable key Three would identify programs by the closure's text.
  material.customProgramCacheKey = () => 'map-scene';
  // What else of the material Three keys its program by and can differ between surfaces.
  const key = `${JSON.stringify(defines)}|${material.side}|${alpha === 'cutout'}|${pass.clipping.length}`;
  let program = pass.programs.get(key);
  if (program === undefined) pass.programs.set(key, program = pass.programs.size + 1);
  material.userData['program'] = program;
  return { material, setTime };
}
