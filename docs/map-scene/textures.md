# Textures

Implemented by:

- Bake: `crates/source-assets/src/map_scene/gather.rs` reads and decodes the
  textures through `crate::vtex` (`vtex/mips.rs` for material textures,
  `vtex/blocks.rs` for lightmaps).
- Record: `map_scene/texture.rs`.
- Web: `apps/web/src/data/vmsc/textures.ts` decodes them, and
  `apps/web/src/domain/scene3d/mapSceneTextures.ts` uploads them.

The map's materials, the sky's materials and the lightmap all share the one
`textures` array. Materials and the lightmap name its entries by index. A
texture that two materials use, or that one material uses twice, is stored
once.

## Members

`textures[i]`:

| Member | Type | Meaning |
|---|---|---|
| `encoding` | string | One of the encodings below |
| `mips` | array | Levels, largest first, uploaded exactly as listed |

`mips[j]`:

| Member | Type | Meaning |
|---|---|---|
| `width`, `height` | u32 | Edges of the level, in texels |
| `offset` | integer | View into the binary section |
| `length` | integer | Bytes of the level |

## Encodings

| `encoding` | Bytes | Used for |
|---|---|---|
| `bc1` | 8 per 4x4 block | Colour |
| `bc3` | 16 per 4x4 block | Colour |
| `bc7` | 16 per 4x4 block | Colour, the lightmap's four-channel shadows |
| `rgba8` | 4 per texel, row major | Colour that is not handed on as blocks |
| `r8` | 1 linear byte per texel | Masks that are not handed on as blocks |
| `rg8` | 2 linear bytes per texel, red then green | Two-channel masks that are not handed on as blocks |
| `bc4` | 8 per 4x4 block | Masks; the lightmap's sun shadows |
| `bc5` | 16 per 4x4 block, red then green | Two-channel masks; the lightmap's shadows of two channels |
| `bc6h` | 16 per 4x4 block, unsigned | Lightmap irradiance only |

Block sizes round each edge up to whole blocks. BC1, BC3 and BC7 blocks pass
through as stored when every level has an edge WebGL accepts for compressed
data. Every other colour texture is decoded to `rgba8`. Masks follow the same
rule: compiled ATI1N and ATI2N masks pass through as `bc4` and `bc5`, else
decode to `r8` and `rg8`.

The texture does not say whether colour is sRGB. That follows from the member
that names it. The web reads these as sRGB: base colours, layer colours, the
colour overlay, decals, self illumination masks, transmissive colours and
water debris. It reads these as linear: heights, tint masks, blend masks, water
waves and the lightmap.

Colour textures, self illumination masks, transmissive colours and tint masks
ship at most 512 texels on their larger edge.
Data textures ship at most 256: heights, blend masks, colour variation and the
water sheets.
Compiled chains usually stop at 4x4, so a renderer must not sample below the
last level listed.

## Slots

A reference names a texture whose encoding its slot accepts:

| Slot | Accepts |
|---|---|
| Colour (`Slot::Colour`) | `bc1`, `bc3`, `bc7`, `rgba8` |
| Colour or mask (`Slot::ColourOrMask`, a mask blend's mask only) | the colour and mask encodings |
| Tint mask | `r8`, `rg8`, `bc4`, `bc5`; green tints layer 2 when it tints the layers of a blend apart |
| Lightmap irradiance | `bc6h`, exactly one level |
| Lightmap shadow | `bc4`, `bc5` or `bc7`, exactly one level |

The lightmap textures clamp, where every material texture repeats. No material
slot takes `bc6h`. A colour slot may name a `bc7` shadow texture and a mask
slot a `bc4` or `bc5` one; the bake never shares one, and the renderer makes a
texture per index and wrap, so the lightmap's still clamps.

## Rules

`texture::check_levels` enforces these, and so does `decodeTextures`:

- A texture has at least one level.
- Every level has non-zero edges, and its `length` equals what its encoding
  needs for those edges. A short or long level would only show as a GL error
  and a black surface.
- Every level lies inside the binary section, at an offset that is a multiple
  of four.

Material and lightmap references are checked against these slots in
[material](material.md) and [lighting](lighting.md).
