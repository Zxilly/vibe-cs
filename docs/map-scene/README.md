# VMSC map scene

`VMSC` is the one artifact the 3D preview loads for a map: its render geometry,
materials, textures, baked lighting, skies and fog. `crates/source-assets` bakes it
from the installed CS2 packages (`build_map_scene`), the runtime caches and
serves it, and `apps/web/src/data/mapSceneBinary.ts` decodes it. No game bytes
are committed; the checked-in fixture is synthetic.

## Container

Little endian throughout. Nothing is compressed, so a browser builds typed
arrays straight onto the received buffer.

| Offset | Type | Meaning |
|---:|---|---|
| 0 | 4 bytes | ASCII `VMSC` |
| 4 | u32 | Version `8` |
| 8 | u32 | JSON manifest length, a multiple of four |
| 12 | u32 | CRC32/IEEE of every byte from offset 16 on, manifest included |
| 16 | JSON | The manifest, UTF-8, padded with spaces to its stated length |
| 16 + length | bytes | The binary section |

- Every manifest offset counts from the start of the binary section and is a
  multiple of four. The writer pads each view with zeros to the next multiple of
  four, so views never share a word.
- A member that does not apply is written as `null`, never left out.
- No artifact exceeds `MAP_SCENE_MAX_BYTES` (384 MiB); the cache and every
  consumer use this bound.
- The views lie in the binary section in the order the encoder appends them.
  Consumers read them only through their offsets.

The container is implemented by `map_scene/format.rs` (`container`, `parse`,
`view`). The web decoder checks magic, version, manifest length and view bounds.
It leaves the CRC to the Rust disk cache.

## Manifest

| Key | Type | Section |
|---|---|---|
| `position` | object | The position grid of the map's batches: [geometry](geometry.md) |
| `textures` | array | Every texture, shared by the map's and the sky's materials and the lightmap: [textures](textures.md) |
| `materials` | array | Materials, with their [blend](blend.md) and [water](water.md) members: [material](material.md) |
| `batches` | array | The map's batches in draw order: [geometry](geometry.md) |
| `lighting` | object | Sun, lightmap and the lights shaded at run time: [lighting](lighting.md) |
| `post` | object | Eye adaptation, tone curve, bloom, vignette and colour correction table: [post](post.md) |
| `sky` | object or `null` | The 3D skybox: [sky](sky.md) |
| `cubes` | array | The cubes of the 2D sky, the cubemap fog and water reflections: [backdrop](backdrop.md) |
| `backdrop` | object or `null` | The 2D sky: [backdrop](backdrop.md) |
| `fog` | object | Gradient and cubemap fog: [fog](fog.md) |

JSON member names are camelCase. They are the serde names of the record types
in `crates/source-assets/src/map_scene/<section>.rs`. Indices, counts, offsets
and lengths are JSON integers; the encoder writes them from `usize`, and the
web decoder requires safe non-negative integers. Field-level meaning stays
in the rustdoc of those types; these pages give the shape, the views and the
rules.

## Validation order

`map_scene/format.rs` `check` runs every time an artifact is read back from
disk, and the web decoder mirrors it. The order matters:

1. The map's position grid (`geometry::check_grid`).
2. Every texture level (`texture::check_levels`).
3. The lightmap textures and the lights (`lighting::check_lighting`).
4. The post processing (`post::check`).
5. Every material (`material::check`), including its blend and water checks.
6. Every map batch (`geometry::check_batch`), lit as its material and the
   scene's lightmap say.
7. The 3D skybox (`sky::check`), whose batches are never lightmapped, and its
   gradient fog.
8. Every cube (`backdrop::check_cubes`).
9. The 2D sky (`backdrop::check`).
10. The fog (`fog::check`).
11. The environment maps that water reflects (`water::check_captures`).

A failure is `InvalidResource` with a `map scene: ...` message. An oversized
artifact is `LimitExceeded`.

## Version and revision

- `VERSION` (`map_scene/format.rs`, `VERSION` in `mapSceneBinary.ts` and in
  `dev/mockMapSceneWriter.ts`) is the container layout. Raise it when the
  header or the meaning of the container changes, when a view is added or
  removed, or when the manifest gains or loses a member, so that a reader of
  the other layout stops at the version check.
- `MAP_SCENE_REVISION` (`map_scene/mod.rs`) is part of the runtime cache key
  (`crates/runtime/src/source_assets/scene.rs`). Raise it whenever the same
  packages would now give different bytes, including any manifest or view
  change. Parallel changes each raise it; when merging, take the highest value
  plus one.

## Golden fixture

`crates/source-assets/tests/fixtures/map_scene.vmsc` holds a little of every
section. It is built in code by `golden_scene` in `map_scene/tests.rs`.
`reproduces_the_golden_fixture` requires the encoder to reproduce it byte for
byte. The web tests read the same file: `mapSceneBinary.test.ts` directly, and
`mapSceneObjects.test.ts` and `Scene3DRenderer.interaction.test.tsx` through
`domain/scene3d/mapScene.testing.ts`.

After a deliberate format change, rewrite it, then rerun the web tests:

```powershell
$env:VIBE_WRITE_FIXTURE = '1'
cargo test --locked -p vibe-cs-source-assets golden_fixture
Remove-Item Env:VIBE_WRITE_FIXTURE
```

Never merge two versions of the fixture by hand: regenerate it.

## Build pipeline

`map_render` assembles a map into batches and lighting. `map_scene` gathers
the textures, drops what cannot be drawn and encodes the rest.

| Module | Reads | Gives |
|---|---|---|
| `map_render/nodes.rs` | World nodes (`.vwnod`): scene objects, material overrides, aggregate fragments, clutter, layers | Placements of model draws |
| `map_render/streams.rs` | Vertex streams a node binds to single draw calls | Paint, colour and baked light overrides |
| `map_render/model.rs`, `vbib.rs` | Compiled models: LOD 0 draws, buffers in KV3 or `MBUF` | Positions, coordinate sets, paint, colours, lightmap coordinates |
| `map_render/entities.rs` | The entity lumps | Entities with typed key values |
| `map_render/props.rs`, `pose.rs` | Entities that draw a model, and their spawn pose | More placements |
| `map_render/batch.rs` | Materials (`crate::material`) of every placement | `MapRenderBatch`: one per material and draw order |
| `map_render/lighting.rs` | `light_environment`, the world's lightmaps | Sun and lightmap blocks |
| `map_render/lighting/lights.rs` | `light_barn`, `light_omni2` and `light_rect` entities | The lights shaded at run time |
| `map_render/post.rs` | The master `post_processing_volume` and its `.vpost` | The eye adaptation, tone curve, bloom, vignette and colour correction table |
| `map_render/probes.rs` | Light probe volumes | Per-vertex light and baked shadows of every lit batch, and the light off the back of one lit from behind |
| `map_render/water_depth.rs` | The assembled water and the floor under it | Each water material's depth |
| `map_render/sky.rs` | `skybox_reference`, `sky_camera` and the sky's own world | The 3D skybox, lit per vertex |
| `map_render/backdrop.rs` | The `env_sky` that shows, its material and cube | The 2D sky |
| `map_render/fog.rs` | `env_gradient_fog`, `env_cubemap_fog` and the `env_sky` or material that colours it | The fog of the map and of its 3D skybox |
| `map_render/envmap.rs` | `env_cubemap`, `env_cubemap_box`, `env_combined_light_probe_volume` and their cube array | The environment map each reflective water reflects |
| `map_scene/gather.rs` | Every texture a material names (`crate::vtex`) | Decoded levels, or the surface left out |
| `map_scene/rebase.rs` | Texture coordinates | Coordinates moved back by whole repeats |
| `map_scene/encode.rs` and the section modules | All of the above | The artifact |

The `impl Writer` blocks are split the same way as the sections. `encode.rs`
holds the `Writer` core, `encode` and `estimate`. Each section module adds the
part it writes.

### What is left out

A surface whose material or base texture is missing or cannot be read, or
whose shader or blend mode cannot be drawn, is left out and counted, as are
tool, sky and depth-feathered surfaces, the haze and glow sheets of the 3D
skybox, and sprite sheets stepped in a way that is not read.

The map fails if surfaces that belong in the picture but cannot be drawn
(missing, unreadable or unsupported materials, or missing textures) account
for more than one triangle in twenty (`MISSING_SHARE`): it would not be the
map anymore. A 3D skybox that would have such holes is left out and noted
instead.

A blend that lacks one of its further textures shows its first layer. Water
whose debris texture is missing goes without debris. A tint mask that cannot be
read leaves its surface tinted all over. A self illumination mask that cannot
be read, or that the compiler averaged to black, leaves its surface emitting
nothing. A 2D sky, a cubemap fog's cube or an environment map that cannot be
had is left out and noted.

For these optional parts, only a package fault (a disk read error or a damaged
archive) fails the build. The build also fails when the world cannot be read,
when the missing share above is exceeded, when the map has no render geometry,
and when the artifact would exceed `MAP_SCENE_MAX_BYTES`.
