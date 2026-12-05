# Materials

Implemented by:

- Bake: `crates/source-assets/src/material.rs` (`classify`, the CS2 material
  reader). `map_render/batch.rs` resolves the material of every placement.
  `map_scene/gather.rs` reads the textures and settles what a surface becomes
  when one of them cannot be read.
- Record: `map_scene/material.rs` (the record, the vertex tint bake and the
  material check).
- Web: `apps/web/src/data/vmsc/materials.ts` decodes them, and
  `apps/web/src/domain/scene3d/mapSceneMaterials.ts` picks the defines and
  uniforms.
- Shader: the surface chunks of `mapSceneShaders.ts` (`FRAGMENT_ALBEDO`,
  `FRAGMENT_TINT`, `FRAGMENT_ALPHA_TEST`, `FRAGMENT_OUTPUT`).

Batches with equal records share one material. Layer blends are described in
[blend](blend.md) and water in [water](water.md).

## Members

`materials[i]`:

| Member | Type | Meaning |
|---|---|---|
| `texture` | integer or `null` | sRGB base colour, also layer 1 of a blend. `null` means white, with the colour coming from the tints. |
| `tintMask` | integer or `null` | A mask texture: where its red is zero, the tint does not apply. Present only when the batch is tinted at all. |
| `tintMaskLayers` | bool | The tint mask tints the layers of a mask blend apart: red layer 1 and green layer 2, each before the two are blended (`csgo_simple_2way_blend` with `F_ENABLE_TINT_MASKS`). A one-channel mask reads green as zero and tints layer 1 only, as CS2 samples it. The blend as a whole is then not tinted again. |
| `alpha` | string | `opaque`, `cutout`, `blend`, `additive`, `multiply` or `mod2x` |
| `alphaCutoff` | f32 | The cutout reference. Zero unless `alpha` is `cutout`. |
| `fog` | string | `tint`, `fade`, `mod2x`, `premixed` or `glass`: how fog meets the surface ([fog](fog.md#where-fog-goes)) |
| `opacity` | f32 | Multiplier of the texture alpha in the blending modes |
| `twoSided` | bool | Drawn from both sides |
| `transmissive` | object or `null` | Only on a lit material without a height or mask blend, water or projection: the light behind the surface passes through it (`F_TRANSMISSIVE_BACKFACE_NDOTL` of `csgo_foliage` and `csgo_complex`). The sun and run-time lights take `max(-n · l, 0)` times this colour beside `max(n · l, 0)` times the albedo, and a probe-lit batch's `backLight` the probes' light off its back ([lighting](lighting.md)). `texture` (integer or `null`): `g_tTransmissiveColor`, an sRGB colour on the base colour's coordinates, times the whole vertex tint; `null` under `F_USE_ALBEDO_FOR_TRANSMISSIVE`, where the colour is the tinted, adjusted albedo. `colorAdjust` (12 f32 or `null`): the rows `csgo_foliage` applies to that texture before the tint under `g_bApplyColorCorrectionToTransmissiveColor`, its contrast, saturation and brightness about the transmissive texture's own average; only with a texture. A material whose texture cannot be read lets no light through. In the installed game de_mirage, de_overpass, de_nuke, de_vertigo and cs_office's foliage and tarps take the albedo; de_mirage's hanging cloth, every de_ancient foliage material and cs_office's `awning_long` have their own texture, on de_ancient far darker than the albedo, and only de_ancient's underbrush cards take the albedo with colour correction. |
| `keepBackNormals` | bool | Only on a two-sided lit material: its back faces are shaded with the stored normal of the front (`F_DONT_FLIP_BACKFACE_NORMALS`), where CS2 otherwise reverses it to face the viewer. Set by some foliage and cloth on Mirage, Ancient, Overpass and Office. |
| `uv` | affine | Colour texture and tint mask coordinates from the first coordinate set, rotation included ([blend](blend.md) defines the affine). The identity on a blend, whose layers transform the sets themselves. |
| `projected` | bool | The colour texture and tint mask are projected along the world axes instead (`g_nUVSet1` 0), as a height layer with `uvSet` 0 is; `uv` then only scales |
| `unlit` | bool | No lighting applies, and its batches carry no light. The shader alone decides it: `csgo_unlitgeneric`, `csgo_effects`, `csgo_black_unlit`, `csgo_decalmodulate`, and `csgo_static_overlay` without `F_LIT`. A blend mode does not: a lit overlay shades its `additive`, `multiply` or `mod2x` colour before the fog and the mix by alpha, and an additive `csgo_complex` adds its lit colour and its self illumination (VRF `RenderSurface`, `FinishSurface`). On the six measured maps (see [fog](fog.md)) this lights one material, de_ancient's candle flame (`csgo_complex` with `F_ADDITIVE_BLEND` and `F_SELF_ILLUM`); none has a lit overlay in blend modes 3 to 6. |
| `scroll` | 2 f32 | Coordinate units per second |
| `animation` | object or `null` | A sprite atlas stepped through in time |
| `selfIllum` | object or `null` | Light the surface emits, added to its lit colour. Only on a lit material without a layer blend or water. |
| `colorAdjust` | 12 f32 or `null` | Rows of a 3x4 matrix applied to the base colour: before the tint on an unlit material, after it on a lit one (a static overlay's or foliage's `g_mTextureColorAdjust`: contrast, saturation and brightness about the texture's average, then the correction tint). Only without a blend or water. |
| `colorAdjustClamped` | bool | The adjusted colour is kept from going below zero, as `csgo_foliage` keeps it; `csgo_static_overlay` does not. Only with `colorAdjust`. |
| `colorBoost` | f32 | Multiplier of the final colour, not of alpha (an effect sheet's `g_flColorBoost`); 1 elsewhere |
| `depthWrite` | bool | Writes depth. Always on opaque and cut out materials; of the blended ones only a translucent `csgo_complex` that is not an overlay (VRF's guess from known shaders). |
| `depthTest` | bool | False draws over everything (`F_DISABLE_Z_BUFFERING`) |
| `blend` | object or `null` | See [blend](blend.md) |
| `water` | object or `null` | See [water](water.md) |

Base coordinates follow VRF: `g_vTexCoordScale`, `g_vTexCoordOffset` and
`g_flTexCoordRotation` scale about the origin and turn about the texture's
centre (`TexCoordXform`). `csgo_lightmappedgeneric` with `F_TEXTURETRANSFORMS`
uses its layer 1 transform, which also scales about the centre
(`SecondaryTexCoordXform`). An atlas cell scales the whole transform, and the
scroll is added last.

Alpha modes, as `crate::material::AlphaMode` defines them:

- `opaque`: the texture alpha holds other data and is ignored.
- `cutout`: texels with alpha below `alphaCutoff` are not drawn.
- `blend`: `source alpha, one minus source alpha`.
- `additive`: `destination + source * alpha`.
- `multiply`: `destination * mix(1, colour, alpha)`.
- `mod2x`: `2 * destination * mix(0.5, colour, alpha)`, with the colour left
  sRGB encoded, so that mid grey changes nothing. An overlay tints the encoded
  colour, and a lit one lights it as it is (VRF `ToBlendModeColor` before
  `ApplyTint`); `csgo_decalmodulate`, the one `mod2x` material whose `fog` is
  `tint`, tints the decoded colour in linear light and encodes the product.

`selfIllum` (VRF `GetSelfIllumination`; `csgo_complex` and
`csgo_vertexlitgeneric` with `F_SELF_ILLUM`, and both lit paths of
`csgo_static_overlay`):

| Member | Type | Meaning |
|---|---|---|
| `mask` | index | sRGB colour texture, sampled at the base colour's coordinates |
| `scale` | 3 f32 | Linear, non-negative: `2^g_flSelfIllumBrightness * g_flSelfIllumScale * linear(g_vSelfIllumTint)` |
| `albedoFactor` | f32 | The emission is `scale * mask * mix(1, tinted albedo, albedoFactor)` |
| `scroll` | 2 f32 | Mask coordinate units per second, on top of the base scroll |

The emission is linear HDR added before the one tonemapping pass. A surface
whose mask is not read, or whose mask the compiler averaged to black (the
default mask every lit static overlay names), emits nothing. Masks on the
second coordinate set are not applied: `F_FORCE_UV2`, or
`g_bUseSecondaryUvForSelfIllum` where the shader has a second set
(`csgo_complex` with `F_SECONDARY_UV`, `csgo_vertexlitgeneric` with
`F_DECAL_TEXTURE`); elsewhere that bool is unread.

`animation`:

| Member | Type | Meaning |
|---|---|---|
| `grid` | 2 u32 | Columns and rows of the atlas |
| `frames` | u32 | Frames stepped through, at most columns times rows |
| `frameSeconds` | f32 | Seconds per frame |
| `offsetSeconds` | f32 | Seconds added to the clock before a frame is picked (`g_flAnimationTimeOffset`) |

## Tints

The material's own tint is not a member. It is baked into the `tints` stream of
each batch, together with the placement tint (see [geometry](geometry.md)). A
height blend is the exception: it keeps the placement tint as stored and tints
each layer itself. Where a `tintMask` is present, the multiplier of the base
colour is `mix(1, tint, mask)`.

`F_NOTINT` drops `g_vColorTint` and the placement tint for the shaders built on
CS2's `surface_base_vs`, but not the layer 1 tint of
`csgo_lightmappedgeneric`; effect sheets and height blends ignore it.

The alpha of the tint is the vertex fade. It is baked raised to
`g_flFadeExponent`, except on height blends, which keep the stored alpha. An
opaque material without a height blend or water discards a pixel where the
alpha is below one and not above a screen-space dither (VRF
`DiscardByVertexFade`).

## Rules

`material::check` enforces these, and so does `decodeMaterial`:

- `texture` is a colour texture. `tintMask` is a mask texture, present when
  `tintMaskLayers` is set, which needs a mask blend.
  `selfIllum.mask` is a colour texture. No slot takes `bc6h`
  ([textures](textures.md)).
- `selfIllum` is only on a lit material without a height or mask blend or
  water, and its `scale` is not negative. `colorAdjust` is only on a material
  without a blend or water, and `colorAdjustClamped` only with `colorAdjust`.
- `colorBoost` is not negative. An opaque or cut out material writes depth.
- Every blend and water texture suits its slot.
- A height blend has the rules in [blend](blend.md). Water has the rules in
  [water](water.md), and a material with water has no blend.
- An animation has at least one frame and no more than its grid holds, and
  `frameSeconds` is positive.
- A `projected` material has no blend, water or animation.
- `fog` suits `alpha`: `fade` only on `blend`, `additive` or `multiply`,
  `mod2x` and `premixed` only on `mod2x`, `glass` only on `blend`. A
  `premixed` material's `opacity` is 1.
- A `transmissive` material is lit and has no height or mask blend, water or
  projection; its `texture` is a colour texture, and `colorAdjust` comes only
  with a `texture`.
