# CS2 render-pass alignment

Vibe CS and the official game must be compared from the same Demo tick, camera
pose, output size, frame rate and color-space contract. A screenshot that only
looks similar is not sufficient evidence.

## Native trace

The native renderer has an opt-in JSONL trace. Set `VIBE_CS_PASS_TRACE` to an
absolute path before starting the renderer.

```powershell
$env:VIBE_CS_PASS_TRACE = 'C:\captures\vibe\pass-trace.jsonl'
pnpm desktop:dev
```

Each line records the map, Demo tick and tick rate, render and output sizes,
MSAA sample count, camera vectors and matrices, and the high-level pass
boundaries. The trace does not add GPU readbacks or change the render graph.
The hidden flash-afterimage priming frame is omitted.

The current pass labels cover the native graph from shadow-map and opaque world
through transparent VFX, volumetric smoke, post-smoke translucency, viewmodel,
effects bloom, post-processing and POV overlays.

## Official capture

The managed HLAE runtime is prepared with the pinned bootstrap command.

```powershell
pnpm hlae:bootstrap
```

The managed session currently records the screen only. The artifact validator
also accepts multi-stream takes for diagnostics. HLAE writes each named stream
in its own directory. The Source 2 hook requires alphanumeric stream names.

```text
takeNNNN/
  screen/00000.tga
  vibeWorld/00000.tga
  vibeDepth/00000.exr
  audio.wav
```

With `depthF` and `afxClassic`, HLAE's [OpenEXR writer](https://github.com/advancedfx/advancedfx/blob/v2.193.2/shared/OpenExrOutput.cpp#L35-L46)
records a float32 Z channel. Only `screen` goes to the MP4 encoder.
`vibeWorld` and `vibeDepth` remain available for diagnostics during staging.

HLAE must be launched through the managed isolated profile with
`-afxDisableSteamStorage` and a job-owned `USRLOCALCSGO` directory. The global
Steam CS2 configuration is never a capture workspace.

## Pixel comparison

Use separate manifests for the official reference and the Vibe CS candidate.
The comparator requires the two manifests to agree on these identity fields.

```text
gameBuild, demoSha256, map, tick, camera, resolution, fps, colorSpace
```

The `camera` value contains the exact pose and FOV used for the frame. A
comparison with mismatched identity metadata fails before image thresholds are
evaluated.

```powershell
pnpm renderpass:compare -- `
  --reference C:\captures\cs2\takeNNNN `
  --candidate C:\captures\vibe\takeNNNN `
  --reference-manifest C:\captures\cs2\takeNNNN\manifest.json `
  --candidate-manifest C:\captures\vibe\takeNNNN\manifest.json `
  --diff-dir C:\captures\diff\takeNNNN `
  --out C:\captures\diff\takeNNNN\report.json `
  --fail-on --max-linear-mae 0.001 --min-exact-ratio 0.995
```

`scripts/compare-renderpasses.py` compares every matching pass and reports
encoded-byte MAE, sRGB-linearized MAE, RMSE, edge error, exact-pixel coverage,
changed-pixel bounds and SHA-256 values. Nested stream names are retained in
the diff output, so `screen/00000` and `vibeDepth/00000` cannot overwrite one
another. When Pillow has no EXR decoder, the comparator checks the
[OpenEXR attribute list](https://openexr.com/en/latest/OpenEXRFileLayout.html#component-three-header)
and reads `dataWindow` for single-part scanline and tiled images. The list
must end within the first 64 KiB. Pixel data can extend beyond that limit.
The fallback reports an exact encoded-byte match only when both headers pass
these checks and the SHA-256 hashes agree. It does not decode the pixels or
verify their completeness. Other cases return `unsupported-format` with both
hashes and any available dimensions.

## Evidence boundary

The original trace/comparator workflow was written before an official GPU
capture and a suitable Demo were available. That historical limitation must not
be used as the current alignment method.

The current reference run uses the FURIA–Falcons Mirage Demo and official
RenderDoc captures under `artifacts/alignment-20261219/official-r2-smoke-rd3`.
The captures are inspected at the draw level, including the active pixel
shader, constant buffers, textures, depth and blend state. VPCF/VPK resources
and Demo events are joined to those draws before changing Vibe CS code. The
same-tick Vibe videos and the render-pass trace remain acceptance evidence.

Final-image comparison alone cannot identify whether a mismatch comes from
sprite sampling, a constant-buffer value, depth ordering, blend state, a
texture, or post-processing. A change is considered grounded only when the
official draw or resource evidence explains the corresponding Vibe path.
