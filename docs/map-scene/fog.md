# Fog

Implemented by:

- Bake: `crates/source-assets/src/map_render/fog.rs` picks the fog entities of
  the map and of its 3D skybox, and reads the cubemap fog's cube through
  `map_render/backdrop.rs`.
- Record: `map_scene/fog.rs` (`GradientFog`, `CubemapFog`, `Fog`, its writer
  and its check). The skybox's gradient is the `gradient` member of
  [sky](sky.md).
- Web: `apps/web/src/data/vmsc/fog.ts` decodes it, and
  `apps/web/src/domain/scene3d/mapSceneFog.ts` holds its GLSL and uniforms.
- Reference: `ValveResourceFormat` `EnvGradientFog.cs`, `EnvCubemapFog.cs`,
  `SceneGradientFog.cs`, `SceneCubemapFog.cs`, `FogSpace.cs` and
  `common/fog.slang`.

`fog` holds the map view's `gradient` and `cubemap` fog, each an object or
`null`. Distances and heights are in map units.

## Gradient fog

| Member | Type | Meaning |
|---|---|---|
| `start`, `end` | f32 | Distance from the camera where the fog starts and is full |
| `exponent` | f32 | Falloff of the distance term |
| `heightStart`, `heightEnd` | f32 | Height where the height term is one, and where it is zero; equal for none |
| `heightExponent` | f32 | Falloff of the height term; zero without a height term |
| `color` | 3 f32 | Linear, times `fogstrength` |
| `opacity` | f32 | `fogmaxopacity` |

The fog is the last `env_gradient_fog` that is not `startdisabled`: each
replaces the one before. `heightfog`, where the entity has it, switches the
height term; otherwise a vertical exponent turns it on. The colour is the sRGB
`fogcolor` made linear.

A pixel at distance `d` from the camera and height `z` takes
`pow(clamp((d, z) * scale + bias, 0.0001, 1), (exponent, heightExponent))`,
with `scale = 1 / (end - start)`, `bias = -start * scale`, and for the height
`1 / (heightStart - heightEnd)` and `-heightEnd` times that. The product of the
two terms times `opacity` mixes the colour towards `color`. As at CS2's lightmap
version 8.2, `d` is the full distance, and pixels nearer than `start` or past
the height term's zero are left alone.

## Cubemap fog

| Member | Type | Meaning |
|---|---|---|
| `start`, `end`, `exponent` | f32 | As for the gradient |
| `heightStart`, `heightEnd`, `heightExponent` | f32 | As for the gradient |
| `lodBias` | f32 | How much denser fog sharpens the cube |
| `opacity` | f32 | `cubemapfogmaxopacity` |
| `brightness` | f32 | Linear multiplier of the cube |
| `yaw` | f32 | Degrees about the vertical axis |
| `cube` | index | Into `cubes` |

The fog is the last `env_cubemap_fog` that is not `startdisabled`. Its colour
comes from `cubemapfogsource`: 0 the texture `cubemapfogtexture`; 1 the
`env_sky` named by `cubemapfogskyentity`, whose turn and brightness it takes;
2 the sky material `cubemapfogskymaterial`. A material's brightness is
`2^(g_flBrightnessExposureBias + g_flRenderOnlyExposureBias)`, times the named
sky's `brightnessscale`. The cube is shipped once even when the 2D sky shows it
too.

The terms are those of the gradient, but clamped only from below; their product
is the blend. The cube is read along the view direction at the level
`saturate(1 - blend * lodBias) * (log2(sourceSize) - 3)`, counted from the
texture's own largest level, and mixed in by `blend * opacity`.

## Where fog goes

Fog goes on every surface's linear light before it blends, ahead of the post
pass. Each CS2 shader picks how fog meets its surface, whatever its blend mode
(VRF `surface_shading.slang` `FinishSurface`); the material's `fog` member
carries the choice ([material](material.md)):

| `fog` | Shaders | What the fog does |
|---|---|---|
| `tint` | every other one, the static overlay's additive and multiply modes and `csgo_decalmodulate` included | The colour takes the fog's colour, before the blend mode's mix by alpha. A `mod2x` factor is tinted in linear light and encoded again. |
| `fade` | `csgo_unlitgeneric` blend modes 1, 4 and 5; `csgo_complex` and `csgo_effects` with `F_ADDITIVE_BLEND` | The colour keeps; alpha is multiplied by the light the fog lets through, after the blend mode's mix. On a `multiply` surface nothing changes, as its blend does not read alpha. |
| `mod2x` | `csgo_static_overlay` blend mode 3 | The factor fades towards its neutral grey, and a saturated fog lifts it towards its hue (`ApplyFogMod2x`). |
| `premixed` | `csgo_unlitgeneric` blend mode 3 | The shader mixes the factor towards grey by its alpha itself, then fogs it as `tint` does an opaque surface and blends it as blend mode 0 (`ApplyFog`); nothing mixes it by alpha after the fog. |
| `glass` | `csgo_glass` | The light the pane lets through is dimmed by the fog, so the pane covers more, and its own light is tinted except for the opaque share of its dust (`GetGlassOutput`, `FogGlass`). |

The shader takes the mode as a uniform, not a define, so that the modes share
programs. A `premixed` factor is mixed towards grey by the texture's and the
vertex's alpha, without the opacity scale, which blend mode 3 does not read
(the material's `opacity` is 1), then tinted in linear light and encoded again
as the decals' is. VRF's `csgo_unlitgeneric` reads its colour as sRGB too, but
mixes the linear colour towards a linear 0.5 and never encodes it again (only
blend mode 7 returns to gamma); the web keeps a `mod2x` factor unconverted, so
that its neutral grey is the stored 0.5, and mixes there. Which of the two
matches the game is not settled. Water fogs its own light only, and what shows
through it is fogged where it lies.

Over de_ancient, de_nuke, de_mirage, de_overpass, cs_office and de_vertigo
(map and 3D skybox materials, as `report_materials` in
`map_scene/real_install.rs` counts them):

| `fog` | de_ancient | de_nuke | de_mirage | de_overpass | cs_office | de_vertigo |
|---|---:|---:|---:|---:|---:|---:|
| `tint` | 188 | 263 | 363 | 412 | 279 | 179 |
| `fade` | 3 (`csgo_unlitgeneric` 2, `csgo_complex` 1) | 1 (`csgo_effects`) | 0 | 0 | 1 (`csgo_unlitgeneric`) | 0 |
| `mod2x` | 0 | 8 | 1 | 8 | 0 | 3 |
| `premixed` | 0 | 0 | 0 | 0 | 0 | 0 |
| `glass` | 0 | 7 | 1 | 2 | 3 | 1 |

None of them uses `csgo_unlitgeneric` blend mode 3 or `csgo_decalmodulate`;
`premixed` and the decals' tint are drawn as VRF reads them, unseen in these
maps.

The 3D skybox takes its own last `env_gradient_fog` that is on, else the map's,
and always the map's cubemap fog. It measures them in map units: a sky distance
`d` is `d * camera.scale`, a sky height `z` is
`(z - camera.origin.z) * camera.scale + reference.z`.

The 2D sky takes no fog: CS2 fogs it only from an `env_fog_controller`, which
none of the six surveyed maps places.

## Rules

`fog::check` enforces these, and so does `decodeFog`:

- `start < end`; `exponent`, `heightExponent` and, for the cubemap fog,
  `brightness` are not negative; `opacity` is 0 to 1.
- Every number is finite, and a gradient's colour is not negative.
- `cube` names one of `cubes`.

A fog whose values would divide by zero, or a cubemap fog whose cube cannot be
read, is left out and recorded in `MapRenderReport.fog_fallback`. Only a package
fault fails the map.

Not drawn: volumetric fog, `env_fog_controller`'s linear fog,
`gradientfogtexture`, and a cubemap fog's cube turned other than about the
vertical axis.
