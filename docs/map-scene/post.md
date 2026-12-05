# Post processing

Implemented by:

- Bake: `crates/source-assets/src/map_render/post.rs` reads the eye adaptation,
  tone curve, bloom, vignette and colour correction table of the map's master
  `post_processing_volume` and its `.vpost`.
- Record: `map_scene/post.rs` (`Post`, `Tonemap`, `Exposure`, `Bloom`,
  `Vignette`, `ColorLut`, `LutView`, the writer and `check`).
- Web: `apps/web/src/data/vmsc/post.ts` decodes it, and
  `apps/web/src/domain/scene3d/mapScenePost.ts` meters and blooms the
  half-float scene and tonemaps and grades it onto the canvas.
- Reference: `ValveResourceFormat` `ScenePostProcessVolume.cs`,
  `PostProcessing.cs`, `PostProcessingVolume.cs`, `WorldPostProcessInfo.cs`,
  `PostProcessRenderer.cs`, `BloomRenderer.cs`, `post_processing.frag.slang`,
  `downsample_bloomthreshold.frag.slang`, `gaussian_bloom_blur.frag.slang`,
  `msaa_resolve.comp.slang` and `common/luminance_histogram.slang`.

## Members

`post`:

| Member | Type | Meaning |
|---|---|---|
| `tonemap` | object | The tone curve and its exposure bias |
| `exposure` | object or `null` | Eye adaptation; `null` where the volume does not set `enableexposure`, and the exposure is one |
| `bloom` | object or `null` | `null` where the volume has no bloom, or none that shows |
| `vignette` | object or `null` | `null` where the volume has none, or one that does not darken |
| `colorCorrection` | object or `null` | `null` where the volume has no table, or turns it off |

`post.tonemap`:

| Member | Type | Source parameter | Meaning |
|---|---|---|---|
| `scale` | f32 | `m_flExposureBias` | The bias and the fixed factor of the curve together: `2.8 * 2^bias` |
| `shoulder` | f32 | `m_flShoulderStrength` | |
| `linearStrength` | f32 | `m_flLinearStrength` | |
| `linearAngle` | f32 | `m_flLinearAngle` | |
| `toeStrength` | f32 | `m_flToeStrength` | |
| `toeNum` | f32 | `m_flToeNum` | |
| `toeDen` | f32 | `m_flToeDenom` | |
| `white` | f32 | `m_flWhitePoint` | Linear white point, `2^white point` |

`post.exposure`, from the volume's keys where `enableexposure` is set:

| Member | Type | Source key | Meaning |
|---|---|---|---|
| `min` | f32 | `minexposure`, else `minlogexposure` | Positive |
| `max` | f32 | `maxexposure`, else `maxlogexposure` | Positive; may be below `min`, as authored |
| `compensation` | f32 | `exposurecompensation` | `2^stops`; positive |

`post.bloom`, from `m_bloomParams` where `m_bHasBloomParams` is set:

| Member | Type | Source parameter | Meaning |
|---|---|---|---|
| `strengths` | 3 f32 | `m_flBloomStrength`, `m_flScreenBloomStrength`, `m_flBlurBloomStrength` | Added, screened and blurred strengths; the largest at least 1e-5 |
| `threshold` | f32 | `m_flBloomThreshold` | As stored |
| `thresholdWidth` | f32 | `m_flBloomThresholdWidth` | At least 1e-4; positive |
| `blurTints` | 5 × 3 f32 | `m_vBlurTint` times `m_flBlurWeight` | Weight of the blur buffers 1/2 to 1/32 of the screen |

`post.vignette`, from `m_vignetteParams` where `m_bHasVignetteParams` is set and
`m_flVignetteStrength` is negative (VRF's `VignetteSettings`):

| Member | Type | Source parameter | Meaning |
|---|---|---|---|
| `center` | 2 f32 | `m_vCenter` | Offset from the aperture's centre, -1 to 1 across it |
| `radius` | f32 | `m_flRadius` | Positive |
| `feather` | f32 | `m_flFeather` | Twice the authored feather; positive |
| `exponent` | f32 | `m_flRoundness` | `1 / lerp(0.125, 0.5, roundness)`, the norm the distance is measured in; positive |
| `scale` | f32 | `m_flVignetteStrength` | `1 + strength`, what remains of the light where the darkening is complete; below one |
| `tint` | 3 f32 | `m_vColorTint` | |

`post.colorCorrection`, from `m_nColorCorrectionVolumeDim` and
`m_colorCorrectionVolumeData` where `m_bHasColorCorrection` is set or left out:

| Member | Type | Meaning |
|---|---|---|
| `size` | u32 | Texels a side, 2 to 64; shipped tables are 32 |
| `offset` | offset | `size³ * 4` bytes: RGBA8 as stored, red fastest, then green, then blue; alpha unused |

## Exposure and the curve

The exposure is one unless the volume sets `enableexposure`. Then it is CS2's
eye adaptation as it converges on a still view (VRF's
`PostProcessRenderer.AutoAdjustExposure`): `0.18 / luminance`, where it is
under `min` then `min`, else at most `max`, times `compensation`. That order,
not a clamp, decides a range stored the wrong way round, as on de_nuke (1 and
0.85): the exposure is `min` wherever the target is under it, that is in any
scene of mean luminance above 0.18, and `max` in darker ones, with a step
between them. Each end is the linear key when it is positive, else 2 to
the log2 key, else 0.25 and 8. The game eases towards the target over time; a
still preview takes the target at once.

`luminance` is metered as the game's histogram does
(`msaa_resolve.comp.slang` and `luminance_histogram.slang`): each pixel's
luminance of the unexposed scene, weights 0.2125, 0.7154 and 0.0721, as one of
255 steps of `log2(max(L, 0.005))` from -8 to 5; the mean step `m` gives
`exp2(m * 13 / 255 - 8)`. The web meters the frame it draws, before the bloom:
a 64x64 one-channel half-float target, each texel the mean step of a 4x4 grid of
its share of the aperture, whose generated mip levels average down to one
texel that the threshold and post passes read. It is a subsample of the
game's every-pixel histogram, and the mean is taken in half floats.

`2.8` (`Tonemap::PRE_SCALE`) is the factor the game applies to the exposed
scene before the curve; `scale` holds it times `2^bias`. The exposed scene the
curve sees is `scene * exposure * scale`.

Where no usable master volume or tone mapping exists, VRF's default filmic
curve `Tonemap::filmic` stands in (shoulder 0.15, linear 0.5 and 0.1, toe 0.2,
0.02 and 0.3, white point 2^4), with the master volume's eye adaptation if there
is one, and `LightingFallback::Tonemap` is reported. Without the `.vpost` there
is no bloom, vignette or table either. The curve, the bloom, the vignette and
the table are read independently: one that cannot be read is left out and
reported (`LightingFallback::Tonemap`, `Bloom`, `Vignette` or
`ColorCorrection`) and the others stay. The 3D skybox is drawn with the map's
post processing.

## Bloom

CS2's bloom as VRF renders it, in a chain of half-float targets a quarter of
the scene target's size, halving three times:

1. Threshold: each quarter-resolution texel reads a 6x6 block of the scene,
   exposed by `exposure * scale / 2.8` and Karis encoded, averages it into 13
   overlapping bilinear taps, decodes each and scales it by
   `clamp((exposure * luminance - threshold) / thresholdWidth)`, with
   luminance weights 0.3, 0.59 and 0.11 and without the factor 2.8, and weights
   the taps together, times the largest strength. The eye adaptation's
   exposure so enters twice and the bias once, as in VRF's
   `downsample_bloomthreshold` for CS2.
2. Each further level is a 2x2 box of the one above. Every level is blurred
   by VRF's four-tap Gaussian in each direction.
3. From the smallest up, each level adds the one below, upsampled with a tent
   of radius 3.1 texels: `below * prev + level * blurTints[l + 1]`, where
   `prev` is `blurTints[4]` for the smallest and one otherwise. The last sum is
   a 2x2 box of level 1 plus level 0 times `blurTints[0] + blurTints[1]`.

The post pass then composites all three strengths at once, normalised by the
largest; `m_blendMode` is not read, as VRF's CS2 path does not:

- before the curve: `exposed * (1 - blur) + bloom * (add + blur) / largest`,
  in the game's exposure, before its factor 2.8;
- after the sRGB encode: the screened term `b = bloom * exposure * scale / 2.8`,
  `s = clamp(b / (b + 0.187) * 1.035) * screen / largest`, `c + s - c * s`.

A map draws no bloom where a quarter of its aperture is under 16 texels a side.
Bloom whose largest strength is under 1e-5 is left out by the bake.

The threshold is of the exposed luminance before the factor 2.8, while the
curve's white point is of the luminance after it, so a threshold above
`white / 2.8` blooms only light the curve already clips: de_vertigo's 7 is
such a one, and de_mirage's 1.055 over a white point of 2.83 nearly so.

## Vignette

After the bloom and before the curve, as VRF's `ApplyVignette`: with
`d = max(|uv * 2 - 1 - center|, 1e-6)`, `uv` the pixel's place in the aperture,
each edge is `R² * ((R * d.x)^e + (R * d.y)^e)^(-1/e)` for `R` the radius and
the radius plus the feather; `clear = 1 - smoothstep(inner, outer, 1)` and the
light becomes `mix(tint * c, c, clear) * mix(scale, 1, clear)`. Shipped maps
store none that darkens; the mock scene draws one.

## Colour correction

After the screened bloom the encoded colour, clamped to one, is looked up in the
table with linear filtering and its texel centres: `c * (1 - 1/size) +
0.5/size`. VRF's `ColorCorrectionWeight` is never set from a volume and stays
one; only the master volume applies, so the table's weight is one.

## Not applied

The eye adaptation's easing over time, `env_tonemap_controller`, volumes other
than the master, local contrast, the effects bloom of particles, and the
`m_flComputeBloom*` parameters, which VRF does not read either.
`m_flSkyboxBloomStrength` and the bloom start value VRF parses and blends but
never draws with, so they are not read.

## Rules

Every number is finite: the bake refuses a curve, bloom or vignette whose
numbers single precision cannot hold, and drops an eye adaptation whose
exposure would overflow; JSON holds no other. `thresholdWidth` is positive,
and the largest strength at least 1e-5, as the post pass divides by it. The
exposure's ends and compensation are positive. A vignette's radius, feather and
exponent are positive and its scale below one.
A table is 2 to 64 texels a side, and its view lies inside the binary section
at a multiple of four. The web decoder checks the same, and that there are three
strengths and five blur tints.
