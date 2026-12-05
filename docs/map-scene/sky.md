# 3D skybox

Implemented by:

- Bake: `crates/source-assets/src/map_render/sky.rs` finds the
  `skybox_reference`, assembles the sky's own world like a map
  (`map_render::world`), reads its `sky_camera`, and samples its lightmap per
  vertex. `map_scene/mod.rs` `finish` leaves out a skybox that would have holes.
- Record: `map_scene/sky.rs` (`Sky`, `SkyCamera`, its writer and its check).
  Its batches use the [geometry](geometry.md) records.
- Web: `apps/web/src/data/vmsc/sky.ts` decodes it, and
  `apps/web/src/domain/scene3d/mapSceneSky.ts` draws it with its own camera
  before the map.
- Reference: `ValveResourceFormat` `SpawnGroupLoader.cs`, `SkyTransform.cs`
  and `SkyCamera.cs`.

`sky` is a small world drawn behind the map with a scaled camera, or `null`.

## Members

| Member | Type | Meaning |
|---|---|---|
| `reference` | 3 f32 | Where the map places it, in map space |
| `camera` | object | `origin` (3 f32) and `scale` (f32) |
| `sunDirection`, `sunColor` | 3 f32 each | The skybox's own sun, as in [lighting](lighting.md) |
| `gradient` | object or `null` | Its own gradient fog, else the map's, with the members of [fog](fog.md) in map units |
| `position` | object | The position grid of `batches`, in sky space |
| `batches` | array | In draw order, with the [geometry](geometry.md) layout |

A camera at map position `p` sees the sky from
`(p - reference) / camera.scale + camera.origin`. Without a `sky_camera` the
camera is the sky's origin at one to one. A scale is a positive whole number.

The skybox shares the `textures` and `materials` arrays with the map. Its
batches are lit per vertex if at all: the scene ships no lightmap of the sky,
so its lightmap is sampled into the `light` stream, with the probes standing in
where it is unlit.

## Rules

`sky::check` enforces these, and so does `decodeSky`:

- `camera.scale` is positive.
- `gradient` follows the gradient fog rules of [fog](fog.md).
- The grid steps are positive.
- Every batch passes the [geometry](geometry.md) rules, checked as in a scene
  without a lightmap: no sky batch has `lightmapUvs`.

A skybox that cannot be read is left out, and the map is drawn without it. So
is one whose surfaces that cannot be drawn (missing, unreadable or unsupported
materials, or missing textures) would leave holes (more than one triangle in
twenty, `MISSING_SHARE`). The reason is recorded in
`MapRenderReport.sky_fallback`. Only a package fault fails the map.
