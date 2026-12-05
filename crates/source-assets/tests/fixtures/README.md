# Original fixtures

No file here contains any game resource. All are intentionally small and can be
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

A synthetic map scene in the `VMSC` version 13 format the 3D preview loads, with
something of every section: a floor, a tinted cutout panel with a tint mask, a
red overlay, a decal with a linear normal/roughness texture and a separate AO mask, one surface per layer-blend kind, water, an animated scrolling
surface, baked lighting by lightmap and by vertex, a 3D skybox and a sky cube.
A Rust test asserts that the encoder reproduces it byte for byte, and the web
decoder test reads it.

Rewrite it after a deliberate change of the format:

```powershell
$env:VIBE_WRITE_FIXTURE = '1'
cargo test --locked -p vibe-cs-source-assets golden_fixture
Remove-Item Env:VIBE_WRITE_FIXTURE
```

## `map_light_probes.vlpv`

The `VLPV` version 1 fixture contains a rotated 2¡Á2¡Á2 probe box. Each cell
stores six little-endian RGB9_E5 irradiance values and one sun visibility byte.
The Rust and web readers share this fixture. The same golden fixture command
above recreates both the scene and its probe file.

## `player_kit.vpkt`, `player_weapon.vskm`, `player_agent.vskm`

Synthetic player assets in the `VPKT` version 2 and `VSKM` version 4 formats
(`src/player_assets/format.rs`): a five-bone kit with the six class stances,
one run clip, one weapon delta and two weapon entries; and a two-bone model of
two quads, one with a BC1 texture, a tint, two sides and an alpha test at one
quarter, one with a baked RGBA skin whose alpha is metalness, once as a weapon (with `attach` and linear surface maps) and once as an agent.
A Rust test asserts that the encoders reproduce them byte for byte; the web
readers' tests read them.

Rewrite them after a deliberate change of the formats:

```powershell
$env:VIBE_WRITE_FIXTURE = '1'
cargo test --locked -p vibe-cs-source-assets player_fixtures
Remove-Item Env:VIBE_WRITE_FIXTURE
```
