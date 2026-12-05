# VMAP map geometry

VMAP is the local cache of Vibe CS's simplified Source 2 world geometry, read
by the Rust camera diagnostics only. The implementation is
`crates/source-assets/src/geometry_binary.rs`. It contains locally extracted
collision geometry, never bundled game assets. The 3D preview draws the textured
`VMSC` v13 map scene (`crates/source-assets/src/map_scene/format.rs`). The optional
actor lighting grid samples the installed map's ambient probes and direct-sun visibility in
Source coordinates. Player and weapon shaders sample this grid separately
from the static world's lightmaps. Its four-byte cells store three irradiance
channels as `(byte / 255)^2 * 4` and a linear sun-visibility channel, with X
varying fastest.

VMSC declares whether the map has volumetric lighting in `has_light_probes`. The preview requests a separate `VLPV` v1 file for replays with volumetric smoke. Its ordered volumes retain the installed map’s bounds, rotation, scale and probe resolution. Each X-major cell stores six little-endian RGB9_E5 words in +X, +Y, +Z, −X, −Y, −Z order. Each volume also stores its sun visibility as R8, with a single byte for a constant field. The preview samples these volumes at the smoke grid’s 32³ cell centers and uploads the resulting RGBA16F field.

Coordinates remain Source game units, with Z up. Each component is rounded to
1/16 unit before welding. Decoding restores `f32` vertices and `u32` triangle
indices; it must not apply a map radar transform. Scene rendering handles the
Source-to-view coordinate basis separately.

The 32-byte header uses little-endian integers:

| Offset | Type | Meaning |
|---:|---|---|
| 0 | 4 bytes | ASCII `VMAP` |
| 4 | u16 | Version `3` |
| 6 | u16 | Coordinate scale `16` |
| 8 | u32 | Vertex count, 1–2,000,000 |
| 12 | u32 | Triangle count, 1–4,000,000 |
| 16 | u32 | Included physics shape count |
| 20 | u32 | Excluded physics shape count |
| 24 | u32 | Decompressed payload byte length, at most 128 MiB |
| 28 | u32 | CRC32/IEEE of the decompressed payload |

The remaining bytes are one complete **zlib** stream (DEFLATE with zlib wrapper,
not gzip or raw DEFLATE). Browsers can use `DecompressionStream('deflate')`.
Decoders must enforce the declared output bound while inflating, require stream
completion, reject trailing compressed bytes, and verify the CRC.

The decompressed payload consists of canonical unsigned base-128 varints:

1. `vertex_count * 3` coordinate values in XYZ order. Maintain three signed
   integer accumulators, initially zero. Zigzag-decode each value, add it to the
   corresponding axis accumulator, and divide by 16 to get the coordinate.
2. `triangle_count * 3` indices. Maintain one signed integer accumulator,
   initially zero. Zigzag-decode each value and add it to the accumulator. The
   result is the next zero-based vertex index.
3. Convex-solid count, then a vertex count and vertex-index sequence for each
   original convex hull. Every count is a zigzag varint relative to zero;
   each solid's index accumulator starts at zero. A solid has at least three
   vertices; total references are bounded by 12,000,000.
4. Closed-mesh count, then a triangle count and triangle-index sequence for
   each original physics mesh. Counts and sequences use the same reset rules.
   Each group has at least four triangles. Triangle references must be in
   range and unique across all groups. Original winding is preserved, including
   oppositely oriented inner shells that represent cavities.

Both group counts are bounded by the included shape count. The native runtime
uses this membership for solid-interior queries.

Zigzag decoding is `(value >> 1) ^ -(value & 1)`. Each varint uses at most five
bytes; its fifth byte must be at most 15. Overlong encodings are rejected.
Decoded quantized coordinates must remain in `[-16,000,000, 16,000,000]` and
indices in `[0, vertex_count)`. No payload bytes may remain after all records.
Unsupported versions return an error; there is no compatibility reader.

## Collision filtering

The extractor retains default world collision and explicit `solid`,
`CONTENTS_SOLID`, or `blocklos` geometry. It excludes window/no-LOS, sky,
player/NPC/navigation/grenade/drone-only clips and light/sound-only tools.
`passbullets` alone is used for grates and railings and does not establish an
opaque barrier; an explicit solid tag still takes precedence unless a no-LOS
tag is also present. Unknown interaction tags fail extraction.

Surface properties provide a second, independent filter. The installed CS2
`toolsblockbullets_cs` material is invisible (`mapbuilder.nodraw=1`) and uses
the `blockbullets` surface token (`2711388870`). Those faces are excluded even
inside a default solid mesh. A mesh's nonempty `m_Materials` table specifies
one surface index per triangle; otherwise the descriptor's surface applies.
Indices and table lengths are checked before use. Closed-shell membership is
computed after filtering so removed tool faces cannot seal an interior.

Extraction revision `vibe-map-geometry-4` invalidates earlier cached filtering
results; the wire format remains VMAP v3. This is static collision-based
previsualization: it does not reconstruct material alpha, individual grate
holes, moving doors, breakable-state changes or rendered smoke opacity.

For a reproducible local export and persisted round-trip check:

```powershell
cargo run --release --locked -p vibe-cs-source-assets --example geometry_export -- PATH_TO_MAP.vpk artifacts/simple-3d/map.vmap
```

The example prints counts, file size and the VPK-read-to-write time. It then
reads the file back and compares all quantized vertices, indices and shape
counts. Timing is measured with no Vibe CS geometry-cache lookup; operating
system file caches can still be warm.

## VMSC draw sections

Each batch manifest has a `sections` array. An empty array leaves the batch as
one draw. For large opaque or cutout world batches, the encoder can write two to
four sections. Each section stores `indexCount` and three-component `min` and
`max` bounds in the batch's unsigned 16-bit position grid. Its starting index
is the sum of the preceding section counts. Counts are positive multiples of
three and sum to the batch index count. The Rust validator checks that every
indexed position lies inside its section's bounds before serving the scene.

The renderer transforms the bounds to world space once and uses the same
visibility result for colour rendering and the utility depth prepass. Adjacent
visible sections are submitted together, so an entirely visible batch is still
one draw. Sectioning preserves the original vertex and index streams, material
and triangle order. The scene cache revision is `23`.

The lighting manifest includes the enabled master post-processing volume's
`bloom`, or null when the volume has no usable bloom parameters. It stores the
additive, screen and blur strengths, threshold and soft threshold width, five
weights and five linear RGB tints in fine-to-coarse order. The source is the
compiled VPOST in the installed map's search path.
[VRF bloom parameters](https://github.com/ValveResourceFormat/ValveResourceFormat/blob/eae48c065659747a133cb01eab331981c9f29894/Renderer/Renderer/SceneEnvironment/ScenePostProcessVolume.cs#L346-L377)

`lighting.exposure` stores the master volume's enable flag, ordered linear
bounds, adaptation rates in EV per second, `biasScale` from the VPOST's
base-two exposure bias, and `compensation`, two to the power of the volume's
`exposurecompensation` (1 when absent). As in VRF's post-processing renderer,
compensation applies whenever exposure is enabled, locked range included:
automatic exposure multiplies its clamped target by it. `tonemap.scale`
includes the fixed exposure (the lower bound, times `compensation` when
exposure is enabled), the bias and the game curve's fixed 2.8 multiplier for
direct rendering when HDR postprocessing is unavailable. In the HDR path, GPU passes meter the scene
and share the adapted exposure between bloom and the final composite.

A master volume with color correction also supplies `lighting.colorCorrection`.
Its `size` is the LUT dimension. Its `data` offset addresses `4 × size³` bytes
in the binary section, packed RGBA8888 with red varying fastest, green next
and blue last. Both Mirage and Anubis use 32³ entries. The renderer samples
normalized bytes with linear filtering and clamp-to-edge after the screen bloom
blend in gamma space. The master volume has full weight.
[VRF LUT sampling](https://github.com/ValveResourceFormat/ValveResourceFormat/blob/eae48c065659747a133cb01eab331981c9f29894/Renderer/Shaders/post_processing.frag.slang#L111-L116)

## Application cache and routes

The runtime stores both generated files of a map below
`app-data/map-geometry/<map>/`: `<key>.vmap` for camera diagnostics and
`<key>.vmsc` for the 3D preview. A VMAP key is a SHA-256 over the
extraction/format revision and the map package's canonical path, byte length and
nanosecond modification time. A scene key covers the scene revision and the same
three facts of every package the scene is read from, in search order: the map,
its official addon, `csgo/pak01_dir.vpk` and `core/pak01_dir.vpk`, then the
loose package of its 3D skybox. The map's own entity lump names that skybox; one
that a community map keeps inside its addon is covered by the addon's facts. A
changed, added or removed package is rebuilt on the next request. Publication is atomic
and re-checks the key first; obsolete files of the same extension for that map
are retired only after a replacement is complete. Directory capabilities prevent
reads, writes and cleanup from following cache junctions into unrelated files.
Damaged content is checked and regenerated on load.

These are internal application-dispatcher routes, carried through Tauri IPC:

- `GET /api/source-assets/map-geometry`: generated cache file count and total
  bytes, independent of the current CS2 installation.
- `GET /api/source-assets/map-scene/<map>`: a verified `VMSC` scene of at most
  384 MiB, generated when missing or stale; the first generation can take tens of
  seconds. MIME is `application/vnd.vibe-cs.map-scene`; `no-store` prevents a
  browser HTTP cache from hiding package updates. A map whose installed content
  cannot give a scene, or whose scene would exceed the limit, answers 503.
- `GET /api/source-assets/map-light-probes/<map>` returns the installed map’s `VLPV` artifact, limited to 128 MiB, with MIME `application/vnd.vibe-cs.map-light-probes`. The map packages and the extraction revision identify its cache entry. Clearing the map cache removes both geometry and probe files.

- `DELETE /api/source-assets/map-geometry`: clear generated disk files and the
  resident camera BVH. Returns 204 when complete. The next consumer regenerates
  what it needs.
- `GET /api/source-assets/utility-sprites` returns the installed main fire, Molotov center and
  both grenade outline animation atlases, the HE flare texture and the two fire
  particle snapshots, the CT gas flame sequences, and the sampled RG channels of the 128³ smoke noise.
  VSPR v6 also stores the red channel of the engine’s 256² screen-space blue noise in `smokeDither`.
  Its utility manifest includes the cropped BC3 `ctIgnitionBurst` sheet and single-level `heLens` texture.
  `heFireballSmoke`, `heFireballHeat`, and `heFireballFlame` retain their normalized frame rectangles.
  The extractor decodes the installed BC7 smoke and BC1 heat and flame to bounded RGBA8 levels.
  The container cap is 24 MiB.
  Opening only the CS2 content folder leaves this field null. The response is limited to 16 MiB.
  `fireEdge` and `fireFiller` have a particle count and offsets to packed
  float32 arrays for positions, normals and radii in Source coordinates.
  The filler also carries per-particle opacity and authored scratch values.
  Both snapshots preserve their original particle order. The response uses
  `application/octet-stream`, `no-store` and `nosniff`. Its cache key includes
  the sprite format revision and the fingerprints of the game and available engine packages. Updating the package
  or clearing the generated cache regenerates the textures on the next request.

Settings expose only usage and one cleanup action. Cache inspection does not
extract maps and does not wait for a generation in progress. VMAP and scene
generation hold separate locks, so a scene build does not delay camera queries.
Cleanup takes both, including when a requesting view closes during extraction;
workers cannot publish old data after cleanup. Only generated `.vmap`,
`.vmsc`, `.vpkt`, `.vskm` and `.vspr` files are removed, with directory junctions skipped
and file identities verified.

## Player assets

The 3D preview's players come from the same cache root, in
`app-data/map-geometry/player-assets/`: one player kit `<key>.vpkt` (skeleton,
locomotion and weapon actions, and weapon table) and one `<key>.vskm` per agent and per weapon appearance.
Weapon meshes carry display material labels for the replayed StatTrak count
and custom name. The formats are documented in `crates/source-assets/src/player_assets/format.rs`. A
key is a SHA-256 over the kind and its revision (`PLAYER_KIT_REVISION`,
`AGENT_REVISION`, `WEAPON_REVISION`), the request (character; or item, paint
kit, seed and wear in hundredths) and the path, length and modification time of
`csgo/pak01_dir.vpk`, which every player asset and the item schema are read
from. Publishing a kit retires older kits found beside it, as a scene does;
agents and weapons each have keys of their own, so one never retires another,
and those of an older game package stay on disk until the cache is cleared. Builds are serialized
with scene builds under the same lock, so a request may wait out a scene build;
a cold kit, agent or weapon takes about a second, a cached one tens of
milliseconds.

- `GET /api/source-assets/player-kit`
- `GET /api/source-assets/agents/<character>`: a character item definition, as
  in `m_nPawnCharacterDefIndex`.
- `GET /api/source-assets/weapons/<item>?kit=&seed=&wear=`: `kit` omitted or 0
  is the weapon unskinned, whatever `seed` and `wear` say; any other kit needs
  both, with `wear` between 0 and 1. It is drawn at two decimals.

Each answers a verified artifact of at most 64 MiB
(`PLAYER_ASSET_MAX_BYTES`) as `application/vnd.vibe-cs.player-asset`, with
`no-store` and `nosniff`. A malformed parameter answers 400. Without an
installation, or when the installed content cannot give that asset, including
an item that is no agent or weapon, it answers 503 `dependency_unavailable`.
The web's `usePlayerAssets` treats a missing kit as "player models
unavailable": no player can be posed without it.
