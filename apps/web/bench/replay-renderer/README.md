# Real replay renderer benchmark

Install the workspace's web dependencies and compile the catalogs with `pnpm --filter @vibe-cs/web i18n:compile`. Keep fixture files outside tracked source. Use a VMSC map and a current ARPL replay from that map. Set the camera and orbit centre to the same point of interest in each revision being compared.

```sh
node apps/web/bench/replay-renderer/run.mjs --fixture path/to/local-fixture.json --out path/to/result.json
```

Open the printed loopback URL in a foreground hardware-accelerated browser. The page runs the benchmark and writes the JSON through the local runner. To launch an existing WebView2 benchmark host, add `--host path/to/webview2-runner.exe`. The runner passes the URL, a disposable WebView2 profile directory, and a temporary result path to the executable. The host should call `window.labRun()` once `window.labReady` is true and write the returned object as JSON. An initialization failure is exposed as `window.labError`.

## Fixture

Use binary responses from the desktop application configured with your local game installation. Save the map from `/api/source-assets/map-scene/{map_name}` and the replay from `/api/demos/{id}/replay.bin`. The player kit, agents and weapons come from `/api/source-assets/player-kit`, `/api/source-assets/agents/{character}` and `/api/source-assets/weapons/{item}`. The replay format also documents [exporting a real replay from the Rust encoder](../../../../docs/REPLAY_FORMAT.md#verification).

All paths may be absolute or relative to the fixture file. Set the start tick far enough inside the replay to cover every warmup and measured tick. The camera is an existing replay camera sample in Source coordinates. The runner rotates its position and orientation about the Source Z axis through `orbit.target`. The fixed and moving cases advance through the same replay ticks.

```json
{
  "name": "mirage-smoke",
  "map": "de_mirage.vmsc",
  "replay": "mirage.arpl",
  "camera": {
    "position": { "x": -500.70037841796875, "y": -1075.8326416015625, "z": -117.96875 },
    "quaternion": [-0.14843780212023436, 0.07714289372125172, 0.8748223755866724, 0.45464382105436874],
    "fov": 62
  },
  "orbit": { "target": [-625.7003784179688, -897.8326416015625, -193.96875], "radiansPerFrame": 0.004 },
  "tick": 2466,
  "tickStep": 1,
  "viewport": { "width": 1160, "height": 700 },
  "warmup": 18,
  "samples": 60,
  "rounds": 3,
  "actorAssets": {
    "kit": "player-kit.vpkt",
    "agents": [{ "key": 5036, "path": "t-agent.vskm" }, { "key": 5037, "path": "ct-agent.vskm" }],
    "weapons": [{ "key": "7", "path": "ak47.vskm" }]
  }
}
```

`tickStep`, `viewport`, `warmup`, `samples` and `rounds` may be omitted to use the values above. `viewport.aspect` can set a recording aspect ratio for letterboxing. `showUtilities` defaults to `true`. Omit `actorAssets` for a map-and-utility workload. When supplying actor assets, use current VPKT/VSKM files and the normal player asset keys. Use numeric IDs for default agents and string keys for appearances and weapons. The result lists the supplied keys so each run's loaded asset set is visible.

## Compare results

- Keep the renderer configuration, browser/WebView2 runtime, GPU, desktop scaling and fixture files fixed. Report refresh-rate or power changes that affect repeated measurements.
- Check the fixture and asset SHA-256 values, camera samples, framebuffer dimensions, and reference RGBA hashes before comparing per-frame statistics. Each reference hashes the final scheduled fixed or moving frame after timed work completes. Different GPUs can produce different pixels. Source metadata identifies the Git revision and fingerprints staged, unstaged and untracked files in the web source, benchmark, Vite config, web package and dependency lockfile.
- Compare p50 and p95 across rounds. CPU time covers replay updates and whole-frame GPU submission. GPU elapsed queries cover submitted depth, sky and scene work. The result also records total draw calls and triangles for those passes.
- Each case warms the renderer and alternates run order by round. Missing GPU queries appear as null. A GPU disjoint event invalidates the affected round's GPU times.
