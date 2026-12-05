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

A synthetic map scene in the `VMSC` version 8 format the 3D preview loads, with
something of every section: a floor, a tinted cutout panel with a tint mask
that lets the light behind it through in a colour-adjusted texture of its own,
with the probes' light off its back, a red overlay, one surface per layer-blend
kind, layer tints from a two-channel mask, a self illuminated and faded decal,
a single height layer, a projected glass-fogged pane with a colour adjustment,
water reflecting an environment map, an animated scrolling additive surface
with a colour boost and faded fog that ignores depth, masks in blocks, baked
lighting by lightmap and by vertex, lights shaded at run time with their
shadows in a two-channel lightmap and in the vertices, eye adaptation over an
inverted range, bloom, a vignette and a colour correction table, a 3D skybox
with its own gradient fog, a BC6H sky cube, and gradient and cubemap fog over a
BC1 cube.
A Rust test asserts that the encoder reproduces it byte for byte, and the web
decoder test reads it.

Rewrite it after a deliberate change of the format:

```powershell
$env:VIBE_WRITE_FIXTURE = '1'
cargo test --locked -p vibe-cs-source-assets golden_fixture
Remove-Item Env:VIBE_WRITE_FIXTURE
```
