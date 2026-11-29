/**
 * The Three objects of one map scene, owned by one renderer. Several renderers
 * can be alive over the same decoded scene: they share its typed arrays, never
 * a BufferGeometry or Texture, because disposing one frees it everywhere.
 */
import {
  AdditiveBlending, Box3, BufferAttribute, BufferGeometry, CompressedTexture, CustomBlending, DataTexture,
  DoubleSide, DstColorFactor, FrontSide, Group, LinearFilter, LinearMipmapLinearFilter, Mesh, MeshBasicMaterial,
  MeshLambertMaterial, NoColorSpace, OneFactor, RedFormat, RepeatWrapping, RGB_S3TC_DXT1_Format, RGBA_BPTC_Format,
  RGBA_S3TC_DXT5_Format, RGBAFormat, Sphere, SRGBColorSpace, SrcColorFactor, Vector4, ZeroFactor,
  type Material, type Plane, type Texture,
} from 'three';

import type { MapBatch, MapMaterial, MapScene, MapTexture } from '../../data/mapSceneBinary';

export interface MapSceneObjects {
  readonly root: Group;
  /** World space (Y up). */
  readonly bounds: Box3;
  dispose(): void;
}

const ANISOTROPY = 4;
// BC1 is opaque colour here; its alpha variant would punch holes into walls.
const COMPRESSED_FORMATS = { bc1: RGB_S3TC_DXT1_Format, bc3: RGBA_S3TC_DXT5_Format, bc7: RGBA_BPTC_Format } as const;

function createTexture({ encoding, mips }: MapTexture, srgb: boolean): Texture {
  const { width, height, data } = mips[0]!;
  let texture: Texture;
  if (encoding === 'rgba8' || encoding === 'r8') {
    const raw = new DataTexture(data as Uint8Array<ArrayBuffer>, width, height, encoding === 'r8' ? RedFormat : RGBAFormat);
    // Includes the base level, and is exactly the storage Three allocates.
    raw.mipmaps = [...mips] as unknown as DataTexture['mipmaps'];
    texture = raw;
  } else {
    texture = new CompressedTexture([...mips] as unknown as ImageData[], width, height, COMPRESSED_FORMATS[encoding]);
  }
  texture.colorSpace = srgb ? SRGBColorSpace : NoColorSpace;
  texture.wrapS = texture.wrapT = RepeatWrapping;
  texture.magFilter = LinearFilter;
  texture.minFilter = mips.length > 1 ? LinearMipmapLinearFilter : LinearFilter;
  texture.anisotropy = ANISOTROPY;
  texture.flipY = false;
  texture.generateMipmaps = false;
  texture.needsUpdate = true;
  return texture;
}

const VERTEX_PARS = `
attribute vec4 tint;
uniform vec4 uvTransform;
uniform float depthLift;
varying vec4 vTint;
`;
// Along the view ray, so the vertex covers the same pixels at a nearer depth.
const VERTEX_DEPTH = `
#include <project_vertex>
gl_Position = projectionMatrix * vec4(mvPosition.xyz * (1.0 - depthLift / length(mvPosition.xyz)), 1.0);
`;
// Quantised UVs and the material's UV transform are folded into one uniform;
// the tint is stored sRGB encoded and interpolated linearly.
const VERTEX_UV = `
vMapUv = MAP_UV * uvTransform.xy + uvTransform.zw;
vTint = vec4(mix(
  pow(tint.rgb * 0.9478672986 + 0.0521327014, vec3(2.4)),
  tint.rgb * 0.0773993808,
  vec3(lessThanEqual(tint.rgb, vec3(0.04045)))
), tint.a);
`;
const FRAGMENT_PARS = `
uniform sampler2D tintMask;
uniform float tintCoverage;
varying vec4 vTint;
`;
const FRAGMENT_TINT = `
diffuseColor.rgb *= mix(vec3(1.0), vTint.rgb, texture2D(tintMask, vMapUv).r);
diffuseColor.a *= mix(1.0, vTint.a, tintCoverage);
`;

interface SharedTextures {
  readonly colour: Texture;
  readonly mask: Texture;
}

const isBlended = ({ alpha }: MapMaterial): boolean => alpha !== 'opaque' && alpha !== 'cutout';

function createMaterial(data: MapMaterial, batch: MapBatch, textures: SharedTextures, clipping: Plane[], gridDiagonal: number): Material {
  const { alpha } = data;
  const blended = isBlended(data);
  // Three draws every opaque mesh before the first transparent one, whatever
  // their renderOrder. All overlays go in the transparent list, so that one
  // renderOrder sequence layers blended and depth-writing decals alike.
  const solidOverlay = batch.overlay && !blended;
  const parameters = {
    map: textures.colour,
    side: data.twoSided ? DoubleSide : FrontSide,
    clippingPlanes: clipping,
    transparent: blended || batch.overlay,
    // Nothing to sort between the faces of a surface that writes depth.
    forceSinglePass: solidOverlay,
    depthWrite: !blended,
    opacity: blended ? data.opacity : 1,
    alphaTest: alpha === 'cutout' ? data.alphaCutoff : 0,
    polygonOffset: batch.overlay,
    polygonOffsetFactor: -1,
    polygonOffsetUnits: -4,
  };
  // Additive and modulating surfaces act on pixels that are already lit.
  const material = alpha === 'additive' || alpha === 'multiply' || alpha === 'mod2x'
    ? new MeshBasicMaterial(parameters)
    : new MeshLambertMaterial({ ...parameters, flatShading: true });
  if (alpha === 'additive') material.blending = AdditiveBlending;
  if (alpha === 'multiply' || alpha === 'mod2x' || solidOverlay) {
    material.blending = CustomBlending;
    // A depth-writing overlay replaces the colour although it is listed as transparent.
    material.blendSrc = solidOverlay ? OneFactor : DstColorFactor;
    material.blendDst = alpha === 'mod2x' ? SrcColorFactor : ZeroFactor;
    // The canvas has an alpha channel; changing it would show the page behind.
    material.blendSrcAlpha = ZeroFactor;
    material.blendDstAlpha = OneFactor;
  }
  const uniforms = {
    uvTransform: { value: new Vector4(
      batch.uvStep[0] * data.uvScale[0],
      batch.uvStep[1] * data.uvScale[1],
      batch.uvOrigin[0] * data.uvScale[0] + data.uvOffset[0],
      batch.uvOrigin[1] * data.uvScale[1] + data.uvOffset[1],
    ) },
    tintMask: { value: textures.mask },
    tintCoverage: { value: blended ? 1 : 0 },
    // An overlay lies on its surface, but the two are snapped to the position
    // grid separately and can end up a grid diagonal apart: more than polygon
    // offset covers face-on. Blended overlays also clear the depth-writing ones.
    depthLift: { value: batch.overlay ? gridDiagonal * (blended ? 2 : 1) : 0 },
  };
  material.onBeforeCompile = (shader) => {
    Object.assign(shader.uniforms, uniforms);
    shader.vertexShader = VERTEX_PARS + shader.vertexShader
      .replace('#include <uv_vertex>', VERTEX_UV)
      .replace('#include <project_vertex>', VERTEX_DEPTH);
    shader.fragmentShader = FRAGMENT_PARS + shader.fragmentShader.replace('#include <color_fragment>', FRAGMENT_TINT);
    if (alpha !== 'multiply' && alpha !== 'mod2x') return;
    // Coverage fades the factor towards the value that leaves the pixel alone.
    shader.fragmentShader = shader.fragmentShader.replace('#include <opaque_fragment>',
      `outgoingLight = mix(vec3(${alpha === 'mod2x' ? '0.5' : '1.0'}), outgoingLight, diffuseColor.a);\n#include <opaque_fragment>`);
    // Both factors scale light, but the canvas multiplies encoded values, so the
    // factor is encoded on output. The mod2x texel is the factor itself (it is
    // not sRGB decoded); the blend doubles it, which is undone after encoding.
    if (alpha === 'mod2x') shader.fragmentShader = shader.fragmentShader.replace('#include <colorspace_fragment>',
      'gl_FragColor.rgb *= 2.0;\n#include <colorspace_fragment>\ngl_FragColor.rgb *= 0.5;');
  };
  // Uniforms differ per batch, the source only between these three. Without a
  // stable key Three would identify programs by the closure's own source text.
  const program = alpha === 'multiply' || alpha === 'mod2x' ? `map-scene-${alpha}` : 'map-scene';
  material.customProgramCacheKey = () => program;
  return material;
}

export function createMapSceneObjects(map: MapScene, clipping: Plane[]): MapSceneObjects {
  const disposables: { dispose(): void }[] = [];
  const own = <T extends { dispose(): void }>(value: T): T => { disposables.push(value); return value; };

  const textures = new Map<string, Texture>();
  const texture = (index: number, srgb: boolean): Texture => {
    const key = `${index}:${srgb}`;
    let existing = textures.get(key);
    if (existing === undefined) {
      existing = own(createTexture(map.textures[index]!, srgb));
      textures.set(key, existing);
    }
    return existing;
  };
  // Stand-ins keep every material on the same shader: white colour, full mask.
  const white = own(createTexture({ encoding: 'rgba8', mips: [{ width: 1, height: 1, data: new Uint8Array([255, 255, 255, 255]) }] }, true));
  const fullMask = own(createTexture({ encoding: 'r8', mips: [{ width: 1, height: 1, data: new Uint8Array([255]) }] }, false));
  // A missing attribute reads as black. One buffer serves every untinted batch.
  const untinted = new BufferAttribute(new Uint8Array(65_535 * 4).fill(255), 4, true);

  const root = new Group();
  // Source Z up -> Three Y up, then the map-wide grid the positions are in.
  root.rotation.x = -Math.PI / 2;
  const grid = new Group();
  grid.position.set(...map.origin);
  grid.scale.set(...map.step);
  root.add(grid);
  const gridDiagonal = Math.hypot(...map.step);
  const meshes = map.batches.map((batch) => {
    const material = map.materials[batch.material]!;
    const geometry = own(new BufferGeometry());
    geometry.setAttribute('position', new BufferAttribute(batch.positions, 3));
    geometry.setAttribute('uv', new BufferAttribute(batch.uvs, 2));
    geometry.setAttribute('tint', batch.tints === null ? untinted : new BufferAttribute(batch.tints, 4, true));
    geometry.setIndex(new BufferAttribute(batch.indices, 1));
    geometry.computeBoundingBox();
    geometry.boundingSphere = geometry.boundingBox!.getBoundingSphere(new Sphere());
    const mesh = new Mesh(geometry, own(createMaterial(material, batch, {
      // A mod2x texel is a factor around its 0.5 midpoint, not a colour.
      colour: material.texture === null ? white : texture(material.texture, material.alpha !== 'mod2x'),
      mask: material.tintMask === null ? fullMask : texture(material.tintMask, false),
    }, clipping, gridDiagonal)));
    grid.add(mesh);
    return mesh;
  });

  // Overlays layer beneath other blended surfaces and effects: a higher order on
  // top, within one order the blended ones on the depth-writing ones, and
  // otherwise as listed (the sort is stable).
  const overlays = map.batches
    .map(({ overlay, order, material }, index) => ({ overlay, order, index, blended: isBlended(map.materials[material]!) }))
    .filter((batch) => batch.overlay)
    .sort((a, b) => a.order - b.order || Number(a.blended) - Number(b.blended));
  overlays.forEach(({ index }, rank) => { meshes[index]!.renderOrder = rank - overlays.length; });

  root.updateMatrixWorld(true);
  const bounds = new Box3();
  const box = new Box3();
  for (const mesh of meshes) bounds.union(box.copy(mesh.geometry.boundingBox!).applyMatrix4(mesh.matrixWorld));

  return {
    root,
    bounds,
    dispose: () => {
      root.removeFromParent();
      for (const value of disposables) value.dispose();
    },
  };
}
