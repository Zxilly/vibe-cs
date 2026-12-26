# Watch3D rendering

## Reading a multilevel map

Press `4` for a north-up view, `2` for the angled table and `R` to reset.
From the full map, `[` selects the bottom floor and `]` the top. Step past
either end to return to all floors. The picker also shows living CT and T
counts and the planted bomb so that a fight on the other floor stays visible
in the UI. Choosing a floor manually releases the director.

The map manifest supplies the height intervals in Source coordinates. Nuke
splits at Z = -495, with the boundary on the upper floor. In wide views
automatic floor selection keeps all floors visible. In director mode it follows the observed player,
then the director's subject, then a planted bomb. It waits 0.3 seconds before
crossing floors and 0.8 seconds before dropping a lost subject. Both delays use replay time. The director
and score still see the full frame.

* [OpenReplay](https://github.com/Jlembry/OpenReplay) shows the trade-off
  between stacked and individually selected floors in CS2. Watch3D keeps one
  camera and one world coordinate system, with floor labels in the full view.
* [ArcGIS floor filtering](https://pro.arcgis.com/en/pro-app/3.4/help/data/indoors/visualize-floor-aware-data-using-the-floor-filter.htm)
  applies a selection across related layers. Here the same interval clips
  surfaces, shadows, player markers, utility, tracers and bomb markers.
* [Mapbox indoor mapping](https://docs.mapbox.com/android/maps/guides/indoor/)
  populates its selector from available floors. Single-level maps hide the
  picker. For local overlaps such as Mirage, enable **查看下穿通道** under
  **沙盘显示选项**. This uses the low and high walkable surfaces in the nav mask.
* [Burns and Finkelstein's adaptive cutaways](https://gfx.cs.princeton.edu/gfx/pubs/Burns_2008_ACF/adaptive_cutaways.pdf)
  motivate revealing a subject while keeping its surroundings. The default
  roof mode leaves the building intact until a floor is manually selected.
  The director opens a local sightline in close shots, without punching
  holes into the cached sun shadow. In display settings, **保留** suppresses
  that opening and **剖开** exposes walkable interiors. Press C to toggle
  forced cuts. The underpass control does not enable global roof cutting.

## Buildings and framing

The oblique preset fits the projected building bounds between the controls.
High-angle views hide the reflective glass and video wall. Low-angle studio
views and XR keep them. The map footprint is independent of roof selection.

Some structures have walls but no exterior roof in the exported mesh.
`exteriorPanels.ts` supplies the missing spans for the Nuke west annex,
the Mirage palace and the Cache B hall. The contours and finishes are
measured approximations in Source coordinates. Check wall heights, vents,
open alleys and glTF texture indices whenever these maps are re-exported.
The panels reuse the existing map shader, floor slicing and shadow passes.
Unspecified buildings keep the original geometry.

Inferno scene `ac9390a2` has colour and detail textures but no independent
paint masks. The shader approximates exposed mortar from the existing
paint weight, roughness and occlusion. On flowering vines it uses the
texture's green channel relative to red to keep the petal tint off leaves.
These adjustments use the material families in `infernoFinish`, including
the lower wall's distinct finish. Recheck those assignments and the
Top Mid balcony in first person after any scene revision. Other revisions
use the material data as supplied.

## Native references and costs

Compare `src/renderer/shaders/source2Map.ts` with `map_full.wgsl` and
`shadow_sample.wgsl` under `crates/renderer/src/shaders`. Check the packed
lightmap alpha, directional decode, vertex lighting and material UV sets.
Compare `vpost.ts` with native `post_gpu` and `post.wgsl` for exposure, bloom
weights and display-space compositing. The web renderer uses fixed exposure,
Three.js environment reflections and blur, procedural water and smoke, and
approximate smoke shadows. It does not simulate the native smoke voxel field.

Wide WebGPU views record opaque map draws in a render bundle. Close shots
use per-mesh frustum culling. Three r187 queues bundles until the end of the
pass, which can cover decals and leave water without opaque depth. The local
pnpm patch on the `three/webgpu` entry point preserves submission order.
When upgrading Three, recheck the bundle test and Nuke's yard markings
before removing the patch.

For two floors, opaque triangles are partitioned
once at load time so a floor change can adjust draw ranges. Crossing triangles
still use fragment clipping. Transparent geometry keeps its original order.
Medium quality uses a half-resolution team mask. Low skips bloom and halos.
Maps with water use a single-sample scene depth texture for refraction and
FXAA above low quality. High is the default. On 1× desktop displays high
and ultra request 1.25× and 1.75× shading resolution with 3072 and 4096
shadow maps. Pixel budgets reduce the scale on large displays. Coarse
pointers use smaller budgets and FXAA to limit bandwidth.

## Map detail and grading

From the repository root, point `GAME_DIR` at the installed CS2 content
and `OUTPUT_DIR` at a clean staging directory. The first command needs
FFmpeg with libwebp. Neither step launches the game.

```sh
cargo run --release -p vibe-cs-source-assets --example watch3d_export -- GAME_DIR OUTPUT_DIR
cargo run --release -p vibe-cs-source-assets --example watch3d_export_nav -- GAME_DIR OUTPUT_DIR
```

Publish the staged maps together. The scene revision is the CRC32 of the
glTF document. Both the cache keys and the high-resolution index use it.
Check exterior panel placement and run the Watch3D tests when changing
the source maps. Replace the LUT test checksums only after verifying the
corresponding native VPOSTs. The production EdgeOne bundle excludes
`maps/`. Upload the map files to the configured asset host and publish
`manifest.json` last.

The base export selects a 256 px color mip and 128 px normal and AO
mips when available. High and Ultra can upgrade these to 1024 and 512 px,
respectively. A missing higher mip costs no extra download. The exporter
preserves linear normal, roughness and occlusion channels losslessly and
groups independently decodable images into roughly 512 KiB files.
Serve the map's `quality.glbuf` as a standalone gzip file
(`Content-Type: application/octet-stream`, no `Content-Encoding`). The browser
decompresses the index and verifies the scene revision before using it.

For close shots, `surfaceStream.ts` selects 256-unit cells by projected
area and UV coverage within the active map cut. A separate delivery
order favors central color detail and short transfers. The first three
pack reads may split a large peripheral image from a central one. Once
an image is resident, up to five reads can overlap. Contiguous images
share a single HTTP byte range. Cache Storage supplies overlapping
bytes from earlier shots. A server returning 200 instead of 206 costs
one full pack, which is retained for later requests. Network requests
always use the original URL. No more than one image is installed per
frame, with a 10 ms minimum interval. Estimates for GPU textures including
mips are capped at 96 MiB on High and 192 MiB on Ultra, or one third of
those values on coarse pointers. This excludes base images, pending
decodes and driver overhead. Returning to a wide shot stops new requests
and retains the bounded working set. High and Ultra retain shared mips
within the new budget. Medium releases HD images. The validated index
stays in memory while the same map's
base detail textures remain bound (Medium through Ultra). Switching to
Low or unloading the map releases both.

The 32³ RGBA8 master LUT is sampled in display space after screen bloom
and before flash fade on all tiers. Local volume blending is absent.
Above Low, the composite samples eight neighbors in the scene depth
buffer within a 30-unit radius with a 0.5-unit bias. This approximates
native indirect-light occlusion on the combined HDR color with a 28%
attenuation cap. Soft contacts beneath boots and bodies use a single
draw that updates only changed quad vertices.

The sun uses two depth maps. Layer 3 holds static map casters. Layer 7
holds player bodies and held weapons, including the primitive stand-ins.
The second projection follows the active players in light space, snaps
to whole texels and uses half the static map's side length (1536 at
desktop High). It redraws when a pose, weapon, model, floor population,
sun direction or resolution changes. Clearing the last player clears
the projection once. The smaller visibility of the two samples masks
direct sunlight, leaving baked illumination and spectator markers alone.

Keep `.glbuf` request URLs free of query parameters. IDM can take over a
query-suffixed buffer and return HTTP 204 to the browser. The scene
revision belongs in the Cache Storage key. On a cache miss the browser
revalidates the original file URL. Empty and truncated buffers are
rejected before caching or decoding. Run
`node scripts/check-map-download.mjs 5178 ./download-test` against Vite
to inject a 204 and check recovery, cache contents and HD requests.

## Reproducing the profile

Use Node 24 or 26 and run from `apps/watch3d` with the exported Nuke assets present.
Start `pnpm dev --port 5178 --strictPort` and in another terminal run
`pnpm run profile 5178`. The second argument sets the output directory, the
third selects a tier. For example, `pnpm run profile 5178 ./capture high`
measures the shipping default. With no tier specified the profiler uses
medium to keep the baseline consistent.
Set `CHROME_PATH` to a local Chromium executable if Playwright's matching
browser is unavailable. Use the same script against a second Vite port for
the baseline, keeping assets, browser, GPU, viewport and quality identical.

The script checks WebGPU and the map load, then measures a 1280 × 720
viewport, first empty and then with ten synthetic players, one
moving, and one smoke. Each steady shot warms up for 40 animation frames and saves
240 frame intervals in `timing.json`. Frame rates are 1000 divided by the
mean interval in milliseconds. These are uncapped browser frame intervals,
including CPU scheduling and GPU backpressure. The lower-floor pass uses a
different camera and five players. The approach to B starts without a
warmup to capture streaming stalls. A final steady close-up checks the
loaded result. `slowFrames` counts intervals over 16.67 ms. `packs` is
the cumulative count of distinct successful HD pack URLs. `streamedBytes`
sums their response Content-Length headers, excluding the index and LUT.

On timestamp-query adapters, `gpu` and `gpuMedian` sample render-pass
durations in milliseconds separately from the animation intervals. Motion
continues during sampling to include shadow updates when the moving
player is in the active slice. These
are quantized device timestamps. They exclude CPU work, presentation,
time between passes and texture transfers outside those passes.

Open `action.cpuprofile` in Chrome DevTools to inspect a separate CPU sample
with a requested 200 µs interval. A third pass counts calls and bytes sent
through `GPUQueue.writeBuffer` over 104 frames. It excludes other uploads
such as textures. Check `adapter.directionalAtlas` for a real lightmap in
medium quality and compare the PNGs for matching content before
comparing runs. Alternate the baseline and candidate, discard intervals that
overlap builds, and report the median of repeated runs. Render bundles can
replay draws that do not appear in Three.js per-frame draw counters.

Run `pnpm run profile:quality 5178 ./switch` to measure three High → Medium
→ High cycles at B. Each sample includes the setter and at least 720 ms
of animation intervals, including the frames after the first submit. A
separate fourth pass saves CPU profiles and counts first-frame texture
copies, mip generation, texture allocations and pipeline creation.
`completedMs` measures queue completion from the start of the switch,
including any backlog. `gpuMs` covers timestamped render passes only.
Map textures keep their sampler settings across quality changes (16×
anisotropy on desktop, 8× on coarse pointers) so the change in resolution
and shadow size does not re-upload unchanged image data.

## Testing streaming latency

With the same Vite server, run `pnpm run profile:streaming 5178 ./network`.
Chromium loads Nuke and the base detail textures first. The script then
throttles only its own browser context through the DevTools Protocol.
It interrupts the index and a partially transferred HD pack at 1200 ms
and 2 Mbps, changes floors and pulls back. It checks Chromium cancellation
events, the upload queue and Cache Storage for stale work.

The High preset approaches B with an empty HD cache at local speed,
180 ms and 12 Mbps, then 600 ms and 4 Mbps. A final Medium-to-High
switch at the same close camera checks that neither index nor packs
are fetched again. That sample includes reconfiguring the renderer.
`streaming.json` records response timing, received bytes, canceled
requests, frame intervals, image promotions and the peak texture budget.
`firstMs` and `lastMs` measure until the first and last observed texture
replacements. Neither measures initial map load or GPU presentation.
After the 4 Mbps sample, the harness fixes the water animation and
replays the observed texture replacements at the final camera. It reads
the central 40% of each dimension and compares RGB values with the
fully loaded frame. `center.halfMs` and `center.clearMs` mark the first
promotion after which mean absolute error stays below 50% and 10% of
the initial difference. Pixel readback is outside the timing run.
`bytes`, `abortedBytes` and `indexBytes` distinguish successful HD data,
discarded partial bodies and the spatial index. `peakNetwork` counts
overlapping browser transfers and `peakActive` includes local reads.
Compare `waiting.png` with `loaded.png` to inspect the fallback image.
