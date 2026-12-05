# Water

Implemented by:

- Bake: `crates/source-assets/src/material/water.rs` reads `csgo_water_fancy`
  materials. `map_render/water_depth.rs` measures each water material's depth
  and raises the surface by its plane offset.
- Record: `map_scene/water.rs` (the types, `Water::try_map` and the water
  check).
- Web: `apps/web/src/data/vmsc/water.ts` decodes it, and
  `apps/web/src/domain/scene3d/mapSceneWater.ts` holds its GLSL, defines and
  uniforms.
- Bake: `map_render/envmap.rs` gives water that reflects an environment map
  the one that holds most of its vertices first.
- Reference: `ValveResourceFormat` `csgo_water_fancy.frag.slang`,
  `envmap.slang`, `SceneEnvMap.cs` and `SceneLightingVolume.cs`.

`material.water` describes a water surface. Its colour comes from these members,
not from a base texture. Each member is the shader uniform of the same meaning
(`material/water.rs` names them). Colours marked linear were converted from the
stored sRGB.

## Members

| Member | Type | Source parameter | Meaning |
|---|---|---|---|
| `waves` | index | `g_tWavesNormalHeight` | Normal and height of the waves, linear (colour slot) |
| `debris` | index or `null` | `g_tDebris` | Floating debris with its height in alpha (colour slot) |
| `depth` | f32 | measured | Median depth of the water above the solid floor under it, in Source units |
| `maxDepth` | f32 | `g_flWaterMaxDepth` | In hundreds of units |
| `fogColor` | 3 f32 | `g_vWaterFogColor` | Linear |
| `fogStrength` | f32 | `g_flWaterFogStrength` | |
| `decayColor` | 3 f32 | `g_vWaterDecayColor` | As stored: the shader uses it that way |
| `decayStrength` | f32 | `g_flWaterDecayStrength` | |
| `fogShadowStrength` | f32 | `g_flWaterFogShadowStrength` | |
| `darkening` | f32 | `g_flUnderwaterDarkening` | |
| `waveScale` | 2 f32 | `g_vWaveScale` | |
| `direction` | f32 | `g_flWaterInitialDirection` | |
| `speed` | f32 | `g_flWavesSpeed` | |
| `iterations` | u8 | `g_nWaveIterations` | 1 to 4 wave octaves |
| `frequencyWeights` | 3 f32 | `g_flLowFreqWeight`, `g_flMedFreqWeight`, `g_flHighFreqWeight` | |
| `phaseOffset` | f32 | `g_flWavesPhaseOffset` | |
| `sharpness` | f32 | `g_flWavesSharpness` | |
| `normalStrength` | f32 | `g_flWavesNormalStrength` | |
| `roughness` | 2 f32 | `g_flWaterRoughnessMin`, `g_flWaterRoughnessMax` | |
| `debrisRange` | 2 f32 | `g_flDebrisMin`, `g_flDebrisMax` | |
| `debrisScale` | f32 | `g_flDebrisScale` | |
| `debrisSharpness` | f32 | `g_flDebrisEdgeSharpness` | |
| `debrisReflectance` | f32 | `g_flDebrisReflectance` | |
| `debrisTint` | 3 f32 | `g_vDebrisTint` | Linear |
| `reflectance` | f32 | `g_flReflectance` | |
| `fresnelExponent` | f32 | `g_flFresnelExponent` | |
| `specularPower` | f32 | `g_flSpecularPower` | |
| `specularNormalMultiple` | f32 | `g_flSpecularNormalMultiple` | How far the glint's normal is pushed past the wave normal |
| `bloomBoostStrength` | f32 | `g_flSpecularBloomBoostStrength` | How much the glint's core is boosted |
| `bloomBoostThreshold` | f32 | `g_flSpecularBloomBoostThreshold` | The glint's factor past `1 - threshold` is boosted |
| `reflectionType` | u8 | `F_REFLECTION_TYPE` | 0 a flat colour, 1 the environment map, 2 screen space reflections over it |
| `simpleSkyReflection` | 3 f32 | `g_vSimpleSkyReflectionColor` | Linear; what type 0 reflects |
| `environmentBrightness` | f32 | `g_flEnvironmentMapBrightness` | |
| `glossiness` | f32 | `g_flGlossiness` | The environment map is read at the roughness `1 - glossiness` |
| `reflectionDistance` | f32 | `g_flReflectionDistanceEffect` | How much distance blurs it further |
| `capture` | object or `null` | picked | The environment map it reflects |

The browser has no scene depth to read, so one measured `depth` per material
stands for all of its water. Heights are taken from the water mesh, not from the
raised surface. In the 3D skybox the game reads no scene behind water at all:
its column is `min(maxDepth, 1)`, a hundred units, whatever was measured, and
what it would let through is black: the surface is opaque (`SampleSceneBehind`
and `GetRefraction` under `g_bIsSkybox`).

## Light

The sun and the lights shaded at run time light the waves as any lit surface,
on the wave normal as it is (`DiffuseDirect` and `CalculateBarnLighting` read
`mat.NormalMap`); the thrice steeper normal serves the fresnel, and the six
times steeper one the reflection ([lighting](lighting.md)). The glint is that
direct light, the lights' as well as the sun's, times the sun-aligned specular
factor, the sun's colour and the reflection's share, as `csgo_water_fancy`
makes `SpecularDirect` of `DiffuseDirect`: a light shaded at run time glints
along the sun's reflection, not its own.

- The glint is aligned on the thrice steeper normal pushed further from the
  flat one, `specularNormalMultiple * (1 + distance * 0.0005)` times as far, the
  distance in Source units (in the 3D skybox, scaled by the sky camera's
  scale), so far water sparkles more.
- The factor is `pow(a, e) * 0.1 + pow(a, 10 e)` of that alignment, `e` being
  `specularPower` sharpened by the waves. What it has past
  `1 - bloomBoostThreshold` is boosted by `bloomBoostStrength`: at the
  defaults, 100 and 0.7, a fully aligned glint is about 74 times brighter, and
  its core blooms.
- It takes the reflection's share unclamped, up to 1.5; the colour gives way
  to the reflection by that share clamped to 1.

## Reflections

The reflection normal is stretched in view space before it is used, its
vertical and depth components doubled, so ripples move reflections half as
far across the screen as up and down it and reflections streak vertically.
The environment map and the sky are read along it, and so is the capture's
luminance below.

Type 0 reflects `simpleSkyReflection`. Types 1 and 2 reflect an environment
map: the screen space reflections of type 2 are not drawn. As at CS2's
lightmap version 8.2, water that no environment map covers reflects nothing. In
the 3D skybox, which ships no environment maps, it reflects the 2D sky times
`environmentBrightness`.

The environment maps are the `env_cubemap` (a box of `influenceradius` around
it), `env_cubemap_box` and `env_combined_light_probe_volume` entities that name
a `cubemaptexture` and an `array_index`. They rank by `indoor_outdoor_level`,
highest first, then by volume, smallest first, then by index. A water batch
takes the one that holds most of its vertices, the first of equals, for all of
its pixels: the game blends overlapping maps per pixel and fades their edges,
which is not drawn.

| `capture` member | Type | Meaning |
|---|---|---|
| `cube` | index | Into `cubes` |
| `origin` | 3 f32 | The volume's origin |
| `rotation` | 3 rows of 3 f32 | World to volume, one axis a row |
| `mins`, `maxs` | 3 f32 each | The volume's box, which reflections are corrected against |
| `normalization` | 4 f32 | The capture's luminance along a world direction `n` is `dot((n, 1), normalization)` |

The reflection is the cube along the reflected view, bent towards the normal as
the surface gets rougher and corrected against the box, giving way to the plain
direction with roughness; it is read at the level
`sqrt(roughness) * (log2(sourceSize) - 3)`. VRF reads it at
`sqrt(roughness) * (mipLevels - 2)` (`GetEnvMapLOD`, which skips the smallest
level); the two agree because CS2's environment map arrays stop at 4 texels a
face (all six surveyed maps: 256 texels, 7 levels). It is scaled by
`environmentBrightness` and by `min(1 / luminance, 1)` of the capture along the
reflection normal (`SceneEnvMap.CalculateNormalizationSH`; zero leaves it
unscaled). Environment maps are shipped at most 128 texels wide, down to faces
of one block.

## Rules

`water::check` and the slot check in `material::check` enforce these, and so
does `decodeWater`/`decodeMaterial`:

- `waves` and `debris` are colour textures.
- `iterations` is 1 to 4.
- A material with water has no blend.
- `reflectionType` is 0 to 2, and type 0 has no `capture`.
- A capture names one of `cubes`, its numbers are finite, and its box has
  volume (`water::check_captures`).

Water whose debris texture cannot be read goes without debris
(`unread_layer_textures` in `MapSceneReport`). Water whose environment map
cannot be read reflects nothing, recorded in
`MapRenderReport.capture_fallback`. Water without its waves texture
is left out like any surface whose texture is missing.
