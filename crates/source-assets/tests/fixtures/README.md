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
