# 2D sky and cubes

Implemented by:

- Bake: `crates/source-assets/src/map_render/backdrop.rs` picks the `env_sky`
  that shows, reads its sky material, and reads the cube through
  `vtex/blocks.rs` (`read_vtex_cube`).
- Record: `map_scene/backdrop.rs` (`Cube`, `Backdrop`, `SceneCube`,
  `SceneBackdrop`, their writer and checks).
- Web: `apps/web/src/data/vmsc/sky.ts` (`decodeCube`, `decodeBackdrop`)
  decodes them, and `apps/web/src/domain/scene3d/mapSceneSky.ts` uploads the
  cubes and draws the 2D sky on the far plane.
- Reference: `ValveResourceFormat` `EnvSky.cs`, `SceneSkybox2D.cs` and
  `sky.frag.slang`.

`cubes` lists every cube of the scene: the 2D sky's, the cubemap
[fog](fog.md)'s and the environment maps [water](water.md) reflects. Each is
stored once, however many parts name it; the environment maps come first.
`backdrop` is the 2D sky drawn behind everything, or `null`.

## Cubes

| Member | Type | Meaning |
|---|---|---|
| `encoding` | string | `bc6h` (unsigned, linear HDR) or `bc1` (sRGB) |
| `sourceSize` | u32 | Face edge of the texture's own largest level, which may not be shipped |
| `size` | u32 | Face edge of the first shipped level, 1 to 512 |
| `mips` | array | Levels: `offset` and `length` (integers) of each |

Level `i` has the edge `size >> i` and holds the faces +X, -X, +Y, -Y, +Z and
-Z, one after the other, as stored blocks. Its length is
`6 * ceil(edge / 4)^2` blocks of 16 bytes (BC6H) or 8 (BC1). Sky faces larger
than 512 (`MAX_CUBE_EDGE`) and environment maps larger than 128
(`MAX_CAPTURE_EDGE`) are never shipped, and levels below one block are left
out. Levels that read the texture's blur are counted from `sourceSize`.

CS2 skies are BC6H; a DXT1 sky is decoded as an sRGB BC1 cube, as VRF reads
it. Other formats are not shipped. The environment maps of a world are one
array of BC6H cubes; one cube of it is shipped for each that water reflects.

## The 2D sky

| Member | Type | Meaning |
|---|---|---|
| `cube` | index | Into `cubes` |
| `intensity` | 3 f32 | Linear multiplier |
| `yaw` | f32 | Degrees about the vertical axis |

## Which sky shows

The `env_sky` that shows is the last enabled one of the 3D skybox, otherwise
the last enabled one of the map: each replaces the one before. An `env_sky` is
enabled unless it is `startdisabled` or its `enabled` key is false, and it must
name a `skyname`.

Its sky material names the cube in `g_tSkyTexture`. The intensity is the
`tint_color` (sRGB bytes to linear) times
`2^(g_flBrightnessExposureBias + g_flRenderOnlyExposureBias)` times
`brightnessscale`. Only the yaw of `angles` is used. The sun disc parameters of
the sky material are not read.

## Rules

`backdrop::check_cubes` and `backdrop::check` enforce these, and so do
`decodeCube` and `decodeBackdrop`:

- A cube is BC6H or BC1, `size` is 1 to 512 and at most `sourceSize`, and there
  is at least one level.
- Every level has a positive edge and exactly the length above.
- Every level lies inside the binary section, at an offset that is a multiple
  of four.
- The 2D sky's `cube` names one of `cubes`.

A 2D sky that cannot be read is left out and recorded in
`MapRenderReport.backdrop_fallback`. Only a package fault fails the map.
