# Lighting

Implemented by:

- Bake: `crates/source-assets/src/map_render/lighting.rs` reads the sun and
  the sky's ambient light (`light_environment`) and the world's lightmaps.
  `map_render/lighting/lights.rs` builds the lights shaded at run time.
  `map_render/probes.rs` gives every lit vertex the light of the probe volumes.
  `map_render/streams.rs` reads the light the baker left in vertex streams.
  `map_render/sky.rs` samples the 3D skybox's own lightmap per vertex.
- Record: `map_scene/lighting.rs` (`Lighting`, `Lightmap`, the lightmap and
  light-stream writers, and the lightmap and batch-light checks).
- Web: `apps/web/src/data/vmsc/lighting.ts` decodes it, and
  `apps/web/src/domain/scene3d/mapSceneLight.ts` holds the GLSL and uniforms.
- Reference: `ValveResourceFormat` `World.cs`, `WorldLightingInfo.cs`,
  `SceneLight.cs`, `LightEntity.cs`, `Renderer.cs` (`LendSun`),
  `SceneLightingVolume.cs`, `SceneLightProbe.cs`, `SceneEnvMap.cs`,
  `EnvLightProbeVolume.cs`, `ColorSpace.cs`, `WorldNodeLoader.cs`,
  `RenderableMesh.cs`, `lighting_lpv.slang` and `lighting_barn.slang`.

## Members

`lighting`:

| Member | Type | Meaning |
|---|---|---|
| `sunDirection` | 3 f32 | Source space, unit length, toward the sun |
| `sunColor` | 3 f32 | Linear, with the brightness applied; zero is no sun, or a disabled one |
| `lightmap` | object or `null` | `null` when every lit batch carries its light per vertex |
| `lights` | array | The lights shaded at run time, at most 256; see [Lights](#lights) |

`lighting.lightmap`:

| Member | Type | Meaning |
|---|---|---|
| `irradiance` | index | A `bc6h` texture of one level |
| `shadow` | index | A `bc4`, `bc5` or `bc7` texture of one level: the baked shadows of up to four lights, channel by channel; one means shadowed |
| `sunChannel` | int or `null` | The channel of `shadow` that holds the sun's shadows; `null` when the sun has none |
| `uvScale` | 2 f32 | `atlas uv = stored lightmap uv * uvScale` |

A map without lighting data gets no sun and no lightmap. Its tone curve, bloom
and colour correction are the [post](post.md) record.

The first `light_environment` is the sun. One whose `enabled` is false keeps its
direction and shadow channel at zero brightness, as the game turns it off. A
3D skybox without a `light_environment` borrows the map's sun and sky ambient
light, unshadowed, since its lightmaps have no sun baked in.

The shadow texture is the one texture every shadowed light reads, by its
channel (`bakedshadowindex`, or `bakelightindex`, 0 to 3):

- When a drawn light has a channel, it ships as stored: `bc5` (two channels)
  or `bc7` (four), and `sunChannel` is the sun's channel in it, or `null` (as
  on Office, whose sun has no baked shadows but whose lamps do).
- Otherwise only the sun's channel ships, as `bc4`, with `sunChannel` 0: a BC5
  texture's sun half of each block, which is a `bc4` block as it is, and a BC7
  one's sun channel encoded again, within a fourteenth of each block's range.
  A sun without baked shadows (or a borrowed sun) reads no shadow texture and
  ships one block of zeros, with `sunChannel` `null`.

A channel past what the texture holds reads as the GPU samples it: zero (not
shadowed) in the colour channels, one (shadowed) in alpha, as in the game. A
lit scene needs RGTC as well as BPTC. Lightmap levels larger than 4096 texels a
side are not shipped.

## Per-vertex light

These are the four light streams of a batch (see [geometry](geometry.md)):

| Member | Bytes per vertex | Content |
|---|---:|---|
| `lightmapUvs` | 4 | Two u16, unsigned normalised lightmap coordinates as stored |
| `light` | 4 | RGB: the probes' irradiance as `(rgb / 255)^2 * 4`. A: the share of the sun that reaches the vertex. |
| `shadows` | 4 | The probes' baked shadows of the four light channels, one where shadowed; absent reads as zero |
| `backLight` | 4 | RGB: the probes' irradiance off the back, stored as `light`'s. A: zero. Only on a probe-lit batch of a material lit from behind |

- Every lit batch has `light`. Without probe volumes, a lightmapped batch's
  `light` irradiance is zero, so that its lightmap stands as it is, and a
  vertex-lit batch gets the sky's ambient light and the full sun
  (`LightingFallback::Probes`).
- A lightmapped batch has `lightmapUvs` as well. Its `light` irradiance then
  stands in wherever the baker left the lightmap unlit, and its share of the sun
  is unused. That irradiance is the volumes' alone, never the sky's: the game
  lights a lightmapped surface from its lightmap only, so outside the volumes
  the lightmap stands as it is.
- A batch without lightmap coordinates has `shadows` when the scene draws a
  light with a channel and some vertex is shadowed in one.
- A batch of an unlit material has none of them.
- A draw lit from a vertex stream of baked light takes its irradiance from
  that stream instead of the probes: `COLOR` index 1, `R8G8B8A8`, irradiance
  `(rgb / 255 * 6 * a / 255)^2`, stored in `light` as above with the whole sun
  and no `shadows`, as the game samples no baked shadows for it. The stream is
  the model's own when the draw call has `m_bHasBakedLightingFromVertexStream`
  or bit `0x10` in `m_nFlags`, or one its world node binds over it. Such a
  draw stays lightmapped when it has lightmap coordinates, unless the node's
  override has `m_nAdditionalMeshDrawPrimitiveFlags` holding
  `MESH_DRAW_FLAGS_USE_COMPRESSED_PER_VERTEX_LIGHTING` (bit `0x10`), which
  makes its stream the light over the lightmap too.
  `LightingReport.vertex_lit_draws` counts them,
  `flagged_vertex_light_draws` the draws whose flags ask for a stream, and
  `unread_vertex_light_draws` those of them, not lightmapped, without a stream
  to read, which the probes light.
- The probe-lit vertex of a material lit from behind also takes the probes'
  light off its back, `E(-n)`, into the batch's `backLight`, however dark; its
  share of the sun and shadows are the mean of both sides. A material is lit
  from behind when it is lit, without a height or mask blend, water or
  projection, and either `transmissive` or two-sided without
  `keepBackNormals`. A back face shaded with the reversed normal takes
  `backLight` in place of `light`'s irradiance, as the game samples the probes
  along that normal (VRF `texturing.slang` flips the geometric normal of a
  back face). A transmissive surface adds the light from behind, `backLight`
  on a front face and `light` on a reversed back face, in its transmissive
  colour, not times the albedo (VRF `lighting.slang`,
  `TRANSMISSIVE_GEOMETRIC_NORMAL`; see [material](material.md)). A lightmapped
  surface takes no probe light off its back, nor does a 3D skybox surface lit
  per vertex from its unshipped lightmap: its back faces keep `light`.
## Probe light

Each vertex samples the volumes 2 units off its surface along its normal, the
same world-space normal the fourth word of the batch's `positions` carries
([geometry](geometry.md)), as lightmap version 8.2 blends them (`BlendLightProbeVolumes` in
`lighting_lpv.slang`):

- Volumes apply in order: higher `indoor_outdoor_level` first, then smaller
  box, then lower `handshake`. Each weighs what the ones before it left
  uncovered, until more than 0.99 is covered.
- A volume's weight is the smoothstep of its nearest edge, in units of its box
  grown by 0.1 game units a side. An `env_combined_light_probe_volume` fades
  over its `edge_fade_dists`; an `env_light_probe_volume`, or a fade of zero,
  ends hard at the grown box.
- The entity's `scales` does not resize a volume: the probe grid is the
  unscaled box.
- Where less than 0.99 is covered, the sky's ambient light fills the rest:
  `vertical * normal.z + constant`, built from `skycolor`, `skyintensity`,
  `skyambientbounce` (with its alpha) and the sun as
  `WorldLightingInfo.UpdateAmbientLighting` builds it, or by its
  `lower_hemisphere_is_black` branch when the light has that key. Uncovered
  light is unshadowed. Only a probe-lit vertex takes the sky's light; a
  lightmapped one's stand-in fades out with the volumes.

## Lights

`light_barn`, `light_omni2` and `light_rect` entities whose `directlight` is 2
(dynamic, the default) or 3 (stationary), enabled, with `renderdiffuse` and a
range above 0.0001, are drawn in the map (not its 3D skybox). Each is the
constants of one face of VRF's barn light buffer (`SceneLight.cs`
`ComputeBarnLightFace` and `ComputeOmni2Faces`), Source space:

| Member | Type | Meaning |
|---|---|---|
| `frustum` | 4 x 4 f32 | Clip rows: `clip[i] = dot(frustum[i], (p, 1))`. Lit where `clip / clip.w` lies within (-1, 1) in x and y and (0, 1) in z |
| `bounds` | 3 x 4 f32 | Rows into the light's precomputed box (`precomputedobb*`, shrunk by 0.999): lit where every `dot(bounds[i], (p, 1))` is within one. All zero when it has none |
| `reach` | 2 x 3 f32 | Low and high corners of a box holding everything it lights, for culling |
| `position` | 4 f32 | `w` zero: `xyz` is the unit direction toward the light. Otherwise it shines from `xyz`, falling off as `w / max(distance², w)` |
| `color` | 3 f32 | Linear, `2^brightness * brightnessscale`; scaled by `(sqrt(w) + 100)² / w` for a perspective barn and by 10000 for an omni2 or rect, so that a light is as bright as its brightness 100 units past its luminaire |
| `distanceFade` | 2 f32 | `smoothstep(0, 1, x + y * distance)` |
| `skirt` | 2 f32 | `smoothstep(0, 1, z * x)` and `smoothstep(0, 1, (1 - z) * y)` over the frustum depth `z`; zero is no fade |
| `angleFade` | 2 f32 | `saturate(x + y * dot(forward, toward the light))` |
| `forward` | 3 f32 | Unit, the light's forward axis |
| `segment` | 3 f32 | Half the luminaire's length along its side axis; the angle fade looks toward its nearest point. Zero for a point |
| `edge` | 3 f32 | The frustum's soft edge (`GetBarnLightSoftEdge`): `1 - soft_x`, `1 - soft_y` and the roundness of `shape`, zero for a rectangle |
| `channel` | int or `null` | The baked shadow channel; `null` for a light without baked shadows |

- A barn with `size_params.z` above zero is a perspective frustum from a
  point `1 / size_params.z` behind its origin; otherwise it is orthographic and
  directional. `shear` slants either.
- An omni2 or rect light is the single box `ComputeOmni2Faces` draws for a
  light whose `castshadows` is not 1, the precomputed main box bounding it.
  The game splits one with `castshadows` 1 into perspective faces, each
  bounded by its own precomputed sub-box or by none; it ships as the single
  box with zero `bounds`, which lights every point the faces do, and more
  where the sub-boxes cut them. A rect light is an omni2 of a 90° outer cone.
- A light is shaded from the frustum, box, skirt, distance and angle fades and
  soft edge as `CalculateBarnLighting` does, diffuse only, times
  `1 - dot(baked shadows, one-hot channel)`: the lightmap's `shadow` texture
  on a lightmapped surface, the batch's `shadows` otherwise. A surface takes
  `max(n · l, 0)` times its albedo, and a transmissive one also
  `max(-n · l, 0)` times its transmissive colour (`AddTransmissiveLight`); so
  does the sun. Water takes both on its wave normal, unscaled, and its glint
  is that direct light, the lights' as the sun's, times the sun's specular
  factor and colour (`csgo_water_fancy` `SpecularDirect`).
- The game gates a light's diffuse and transmitted light apart
  (`renderdiffuse`, `rendertransmissive`, both on by default; VRF
  `lighting.slang`). A light without `renderdiffuse` is left out here, and
  every light drawn lets light through. No light2 that is otherwise drawn sets
  either key on de_ancient, de_nuke, de_mirage, de_overpass, cs_office or
  de_vertigo.
- Not applied: cookies (the soft edge stands in), dynamic shadow maps (a
  dynamic light is unshadowed), area luminaires, specular, fog and
  `fademindist`/`fademaxdist`.
- Lights past 256, the brightest kept, or whose constants are not finite are
  left out and counted in `LightingReport.lights_left_out`.

The web puts the lights in a float texture of 14 texels each and lists them in
a grid of at most 32 cells a side over their reach; the longest cell list
bounds the shader's loop.

## Rules

`lighting::check_lighting` and `lighting::check_batch_light` enforce these, and so
does `decodeLighting`/`decodeBatchLight`:

- `irradiance` is a `bc6h` texture and `shadow` a `bc4`, `bc5` or `bc7`
  texture, each of exactly one level, and `sunChannel` one of the channels
  `shadow` holds. No material slot takes `bc6h`. A material may name a `bc7`
  shadow texture as a colour, or a `bc4` or `bc5` one as a mask; the renderer
  makes a texture per index and wrap, so the lightmap's still clamps where the
  material's repeats.
- At most 256 lights, every number finite, `color` and `position.w` not
  negative, and `channel` 0 to 3.
- A batch has `light` exactly when its material is lit.
- A batch has `lightmapUvs` only when its material is lit and the scene has a
  lightmap. 3D skybox batches never have it.
- A batch has `shadows` only when its material is lit and it has no
  `lightmapUvs`.
- A batch has `backLight` only when its material is lit from behind and it
  has `light` and no `lightmapUvs`.

What stood in for missing or unreadable lighting data is reported in
`LightingReport.fallbacks` (`LightingFallback`) of `MapRenderReport.lighting`.
Only a package fault fails the map.
