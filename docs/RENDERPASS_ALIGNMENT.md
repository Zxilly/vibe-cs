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

HLAE writes named streams below each take. A multi-stream take has this shape.
The managed stream names stay alphanumeric because the current Source 2 hook
rejects underscores in stream identifiers.

```text
takeNNNN/
  screen/00000.tga
  vibeWorld/00000.tga
  vibeDepth/00000.tga
  audio.wav
```

The managed artifact validator accepts TGA world streams and OpenEXR depth
frames. The depth stream is retained for diagnostics and is not sent to the
screen encoder.

The application validates every stream and keeps `screen` as the sequence sent
to the MP4 encoder. `vibeWorld` and `vibeDepth` remain available in the take
directory for pass-level diagnostics while the capture job is still staged.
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
another. When Pillow has no EXR decoder, the comparator still reads each
OpenEXR `dataWindow`. Identical EXR bytes are reported as an exact encoded-byte
match with both SHA-256 values. Different EXR bytes produce an explicit
`unsupported-format` result with hashes and any parsed dimensions, so a pixel
threshold is never inferred from an undecoded depth frame.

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
