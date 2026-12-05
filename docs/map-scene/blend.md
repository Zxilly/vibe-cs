# Layer blends

Implemented by:

- Bake: `crates/source-assets/src/material/blend.rs` reads the blend shaders.
  `map_scene/gather.rs` reads their further textures and builds the colour
  matrices of height layers.
- Record: `map_scene/blend.rs` (the types, `Blend::try_map` and the height
  blend check).
- Web: `apps/web/src/data/vmsc/blends.ts` decodes them, and
  `apps/web/src/domain/scene3d/mapSceneLayerBlends.ts` holds their GLSL,
  defines and uniforms.
- Reference: `ValveResourceFormat` `csgo_environment_blend`,
  `csgo_lightmappedgeneric` (`F_LAYERS`), `csgo_simple_2way_blend`, and the
  decal of `csgo_vertexlitgeneric` and `csgo_complex`.

`material.blend` holds further layers over the material's own colour, which is
layer 1. Colours are linear. An affine `uv` is `[a, b, tx, c, d, ty]`, giving
`u' = a*u + b*v + tx` and `v' = c*u + d*v + ty`, applied to the raw coordinate
set. A colour matrix is three rows of four: `out.r = m0*r + m1*g + m2*b + m3`,
and so on. A blend material keeps the raw coordinate sets on its mesh and
transforms them per layer.

`kind` picks the variant.

## `kind: "height"`

Layers are weighted by their height maps and the vertex paint. Source shader:
`csgo_environment_blend`. A single `csgo_environment` layer with its height
texture is a height blend of one layer: it samples its height texture for the
tint mask (green, through its contrast and brightness), is colour corrected and
tinted as a layer, and takes the vertex colour inside the raw green. It is not
weighted, so its batches carry no paint. Its texture tint applies only under
`F_MATERIAL_REFERENCE`, its vertex colour mode is always 0, and it has no
overlay. Without its height texture it is an ordinary material.

| Member | Type | Meaning |
|---|---|---|
| `newBlending` | bool | `F_USE_NEW_BLENDING` |
| `colorTint` | 3 f32 | What vertex paint colour is mixed into |
| `modelTintAmount` | f32 | Share of the placement tint that applies |
| `softnessAtRange` | f32 | `g_flBlendSoftnessDistanceModifierStrength`: how much seams widen with the mip level of the height textures |
| `layers` | array | One to three layers, layer 1 first |
| `overlay` | object or `null` | One colour variation texture shared by the layers |

`layers[i]`: `texture` and `height` (colour slot indices), plus:

| Member | Type | Meaning |
|---|---|---|
| `uvSet` | u8 | 0 projected along the world axes, 1 the first coordinate set, 2 the second |
| `uv` | affine | Layer coordinates; with `uvSet` 0 only its scale applies |
| `correct` | colour matrix or `null` | Colour correction where the tint mask is zero; `null` is none |
| `tinted` | colour matrix | Correction and tint where the tint mask is one |
| `tintMask` | 2 f32 | Contrast and brightness of the height texture's tint mask |
| `modelTint` | bool | The placement tint applies to this layer |
| `vertexColorMode` | u8 | `g_nVertexColorMode`: 0, 1 or 2; any other stored mode is written as 1 |
| `heightScale`, `heightZero`, `softness`, `maskWithHeight`, `underlying`, `colorOverlay`, `colorReplace` | f32 | As the shader's layer parameters |
| `normalReplace` | f32 | `g_flNormalReplace`: how far the layer's flat normal replaces the bevels of the seams below it where the layer lies |
| `heightLodBias` | u8 | Mip levels the shipped height texture lies below the game's full one, so that the softness at range counts levels as the game does |
| `facing` | object or `null` | `direction` (3 f32, Source space), `spread`, `softness`: limits the layer to surfaces that face a direction |
| `effects` | object or `null` | `F_BLEND_EFFECTS_k` of layers 2 and 3: a border and a bevel along the seam with the layers below |

`effects`:

| Member | Type | Meaning |
|---|---|---|
| `border` | object | `spread`, `softness`, `offset`, `tint` (3 f32, linear), `layerAmount` (2 f32: lower and upper side), `tintMask` (bool: only inside the tint mask), `mode` (`multiply`, `replace`, `mod2x` or `colorize`, from `F_BORDER_BLEND_MODE_k`) |
| `bevel` | object | `spread`, `softness`, `offset`, `strength` (-1 .. 1: the ramp height in Source units on the old blending path, how far the normal tilts toward the ramp on the new one), `curve`, `layerAmount` (2 f32): bends the normal the sun lights along the seam; without normal maps it bends the interpolated vertex normal (the face normal on unlit batches) |

Projection, after VRF `planar_projection.slang`: Source positions times
`(-1, 1, -1) / 64` are read on the plane the face looks along most (X reads
`yz`, Y `xz`, Z `xy`), cross-faded with the second plane by
`saturate((|n| - 0.5773) * 2.3657441)` of the two largest normal components.
The frame is built once per fragment and shared by every projected texture.

Seams soften at range as VRF `BlendSoftnessAtRange` does: by the square of the
height texture's mip level (`heightLodBias` added, clamped to the levels the
full texture has, as `textureQueryLod`'s first component is), the screen
change of the height, `softnessAtRange` and each layer's normalised share of
the paint.

`overlay`: `texture` (colour slot), `uvSet`, `uv`, `layerStrength` (3 f32),
`maskStrength` (3 f32), `darkness`, `brightness`.

## `kind: "mask"`

Two layers are weighted by the vertex paint and a blend modulation mask.
Source shaders: `csgo_simple_2way_blend` and `csgo_lightmappedgeneric` with
`F_LAYERS`.

| Member | Type | Meaning |
|---|---|---|
| `layer2` | index | Colour of layer 2 |
| `layer1Uv`, `layer2Uv` | affine | Coordinates of each layer |
| `tint1`, `tint2` | 3 f32 | Linear tints of each layer |
| `mask` | object or `null` | `null` when the paint alone is the weight |

`mask`:

| Member | Type | Meaning |
|---|---|---|
| `texture` | index | Colour or a mask encoding: some blend masks are single-channel |
| `channel` | string | `r`, `g` or `a` |
| `uv` | affine | Mask coordinates |
| `softness` | object | `{"source": "constant", "value": f32}`, `{"source": "maskRed"}` or `{"source": "paintAlpha"}`: how wide the transition is |
| `border` | object or `null` | `offset`, `softness`, `strength`, `tint` (3 f32): a tint along the transition, on layer 1 |

## `kind: "decal"`

A texture on the second coordinate set, multiplied or laid over. Source:
`F_DECAL_TEXTURE` on `csgo_vertexlitgeneric` and `csgo_complex`.

| Member | Type | Meaning |
|---|---|---|
| `texture` | index | Colour slot |
| `multiply` | bool | Multiply instead of laying over |

## Rules

`blend::check` (height blends) and the slot check in `material::check` enforce
these, and so does `decodeBlend`:

- Every texture suits its slot. Only the mask of a mask blend may be a mask
  encoding.
- A height blend has one to three layers. Every layer and overlay `uvSet` is at
  most 2, and every `vertexColorMode` is at most 2. The shader is chosen by
  these. Layer 1 has no `effects`, and a single layer has no `overlay`.
- Layer 1 of a height blend is the material's own colour: `material.texture`
  equals `layers[0].texture`, and the material has no `tintMask`.

A blend that lacks one of its further textures is left out, and the surface
shows its first layer with that layer's whole transform, projected if the layer
is (`unread_layer_textures` in `MapSceneReport`).
