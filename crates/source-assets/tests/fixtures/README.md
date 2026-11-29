# Original fixtures

Neither file contains any game resource. Both are intentionally small and can be
committed; locally exported game maps must remain outside Git.

## `de_fixture.vpk`

An original synthetic floor, one wall and two boxes: 28 vertices and 38
triangles. It passes through the same VPK reader, PHYS/KV3 decoder, collision
filter, mesh builder and VMAP encoder as installed CS2 maps. The runtime cache
tests use it.

Regenerate from the repository root:

```powershell
python scripts/generate-geometry-fixture.py
```

## `map_scene.vmsc`

A synthetic map scene in the `VMSC` version 2 format the 3D preview loads, with
something of every section: a floor, a tinted cutout panel with a tint mask, a
red overlay, one surface per layer-blend kind, water, an animated scrolling
surface, baked lighting by lightmap and by vertex, a 3D skybox and a sky cube.
A Rust test asserts that the encoder reproduces it byte for byte, and the web
decoder test reads it.

Rewrite it after a deliberate change of the format:

```powershell
$env:VIBE_WRITE_FIXTURE = '1'
cargo test --locked -p vibe-cs-source-assets golden_fixture
Remove-Item Env:VIBE_WRITE_FIXTURE
```
