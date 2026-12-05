# Geometry

Implemented by:

- Bake: `crates/source-assets/src/map_render/nodes.rs`, `props.rs` and
  `model.rs` place the draws. `map_render/batch.rs` groups them into
  `MapRenderBatch` and turns their normals into world space.
  `map_scene/rebase.rs` prepares their texture coordinates.
- Record: `map_scene/geometry.rs` (grid, quantisation, splitting, the
  `Writer::batches` stream writer and the batch check).
- Web: `apps/web/src/data/vmsc/geometry.ts` decodes the batches, and
  `apps/web/src/domain/scene3d/mapSceneObjects.ts` builds their geometry.
- Shader: the vertex chunks of `mapSceneShaders.ts`.

Positions are in Source units with Z up. Batches are listed in draw order.
Translucent surfaces (alpha blended, neither water nor an overlay) get a batch
for each 512-unit cell that the centres of their placed draws fall in, so that
a renderer sorting meshes by distance draws them back to front; within one
cell they keep placement order.

## Position grid

`position` (and `sky.position` for the [3D skybox](sky.md)):

| Member | Type | Meaning |
|---|---|---|
| `origin` | 3 f32 | The smallest coordinate on each axis |
| `step` | 3 f32 | Positive; one 65535th of the span on each axis, or 1 for a flat axis |

A position is `origin + q * step`, with `q` a u16. One grid covers a whole batch
list, so surfaces that lie on each other in different batches are quantised to
the same values.

## Batches

`batches[i]` (and `sky.batches[i]`):

| Member | Type | Meaning |
|---|---|---|
| `material` | integer | Index into `materials` |
| `overlay` | bool | Lies on other geometry, so needs a depth offset |
| `order` | i32 | Where overlays cover each other, the higher order lies on top |
| `vertexCount` | integer | 1 to 65535: index 65535 restarts a primitive in WebGL2 |
| `indexCount` | integer | A positive multiple of three |
| `uvOrigin`, `uvStep` | 2 f32 | The grid of `uvs`: `uv = uvOrigin + q * uvStep` |
| `positions` | offset | See below |
| `uvs` | offset | See below |
| `uvs2` | object or `null` | `origin`, `step` (2 f32 each) and `offset` of the second coordinate set; present when the material samples it |
| `tints`, `paint`, `colors` | offset or `null` | See below |
| `lightmapUvs`, `light`, `shadows`, `backLight` | offset or `null` | See [lighting](lighting.md) |
| `indices` | offset | See below |

A source batch larger than 65535 vertices is cut into several batches. The
triangle order is kept, and a vertex shared across a cut is copied into both
batches. Pieces with very wide texture coordinates are moved behind the others,
so that they do not coarsen the grid of the rest (`rebase.rs`). Each batch has
coordinate grids of its own.

## Vertex streams

| Member | Bytes per vertex | Content | When absent |
|---|---:|---|---|
| `positions` | 8 | Three u16 on the position grid, then two i8, signed normalised: the unit normal in Source space, octahedral (below), or zero where the material is unlit. Under ANGLE's Direct3D 11 backend four words draw markedly faster than three, and one stream with the normal faster than two. | Never absent |
| `uvs` | 4 | Two u16 on `uvOrigin`/`uvStep`: the coordinate set the colour texture is laid out on | Never absent |
| `uvs2.offset` | 4 | Two u16 on `uvs2.origin`/`uvs2.step` | Reads as zero |
| `tints` | 4 | sRGB colour and linear alpha: the material tint and the placement tint baked together, `material * mix(1, linear(instance), amount)`, where `amount` is the material's model tint amount (applied at bake time; not a manifest member). Height blends keep the placement tint as stored, because they tint each layer themselves. | White: every vertex untinted |
| `paint` | 4 | Linear weights whose meaning the material kind gives | `(0, 0, 0, 255)` |
| `colors` | 4 | Painted vertex colour | White |
| `lightmapUvs` | 4 | Two u16, unsigned normalised | Not lightmapped |
| `light` | 4 | Probe irradiance, or the vertex stream's baked light, and the share of the sun (whole for the stream) | Unlit material |
| `shadows` | 4 | Baked shadows of the four light channels | Zero: unshadowed |
| `backLight` | 4 | Probe irradiance off the back of a surface lit from behind ([lighting](lighting.md)), stored as `light`'s, and zero; written however dark, as its presence turns the back faces | Back faces take `light`; nothing from behind |
| `indices` | 2 per index | u16 into this batch's vertices; counter-clockwise front faces | Never absent |

`tints`, `paint` and `colors` are left out when every vertex of the batch holds
what an absent stream reads as. `uvs2` is present exactly when the material's
blend samples a second coordinate set (a decal, or a height blend whose layer or
overlay is on set 2). The four light streams follow the rules in [lighting](lighting.md).
A batch with no tinted vertex gets a material record without its tint mask (see
[material](material.md)). Texture coordinates are meaningful only up to whole
repeats, so `rebase.rs` moves pieces far from the origin back by whole repeats
of every transform that samples them, which keeps 16 bits enough.

## Normals

A lit vertex has the normal the model stores for it (`NORMAL` as three floats,
or compressed with the tangent frame in four bytes or, in CS2, one word; see
`model.rs`), turned with the inverse transpose of its placement. A draw without
a readable normal gets the area-weighted normals of its placed faces. The
shader lights the sun with the interpolated normal, reversed on the back of a
two-sided surface unless its material has `keepBackNormals`, and layer blends
project and mask by it.

The normal `n` is stored on the octahedron `|x| + |y| + |z| = 1`: with
`p = n / (|n.x| + |n.y| + |n.z|)`, the pair is `(p.x, p.y)` where `n.z >= 0`,
and `((1 - |p.y|) * s(p.x), (1 - |p.x|) * s(p.y))` otherwise, where
`s(v) = v >= 0 ? 1 : -1`; each part is rounded to `round(127 * part)`, the
first in byte 6 of the vertex and the second in byte 7. The shader reads the
fourth word as a whole and takes the bytes apart itself. To read
it, `n = (a, b, 1 - |a| - |b|)` with `a`, `b` the parts over 127, then
`t = max(-n.z, 0)` is taken off `|n.x|` and `|n.y|` (towards zero), and `n` is
normalised. Axes come out exact.

## Rules

`geometry::check_grid` and `geometry::check_batch` enforce these, and so does
`decodeBatch`:

- Every grid step is positive.
- `material` names a material.
- `vertexCount` is 1 to 65535. `indexCount` is a positive multiple of three, at
  most half the binary section.
- Every stream's view lies inside the binary section, at an offset that is a
  multiple of four.
- The light streams match the material and the scene: see
  [lighting](lighting.md).
- Every index is below `vertexCount`.

The quantisation error is reported as `max_position_error`,
`max_sky_position_error` and `max_uv_error_texels` (in texels of the colour
texture's largest shipped level) in `MapSceneReport`.
