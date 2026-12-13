import {
  Color, DataTexture, RGBAFormat, Texture, Vector2, Vector3, Vector4,
} from 'three/webgpu';
import {
  Fn, If, abs, clamp, cross, dFdx, dFdy, dot, float, frontFacing, length, max,
  normalize, positionLocal, select, texture, uniform, vec2, vec4,
} from 'three/tsl';

export const FALLBACK_NAV_MASK = (() => {
  const tex = new DataTexture(new Uint8Array([0, 0, 0, 255]), 1, 1, RGBAFormat);
  tex.flipY = false;
  tex.needsUpdate = true;
  return tex;
})();

export function createDioramaCutUniforms() {
  const navMaskTex = texture(FALLBACK_NAV_MASK);
  return {
    uRoofCut: uniform(1),
    uRoofZ: uniform(260),
    uDefaultRoofZ: uniform(260),
    uWallCapZ: uniform(480),
    uFloorMinZ: uniform(-200),
    uBackfaceBase: uniform(new Color(0x16171a)),
    uHasNavMask: uniform(0),
    uNavBoundsXY: uniform(new Vector4(0, 0, 1, 1)),
    uNavRangeZ: uniform(new Vector2(0, 1)),
    uClipBoxXY: uniform(new Vector4(-1e6, -1e6, 1e6, 1e6)),
    uCamSourcePos: uniform(new Vector3(0, 0, 1000)),
    navMaskTex,
    setNavMask(tex: Texture) {
      navMaskTex.value = tex;
    },
  };
}

export type DioramaCutUniforms = ReturnType<typeof createDioramaCutUniforms>;

/**
 * Pure TSL playable-area & view-direction smart roof cut.
 * Returns `true` (keep fragment) or `false` (discard fragment) for `material.maskNode`.
 * Because it plugs into `maskNode`, it automatically runs in BOTH the color pass and shadow pass.
 */
export function createDioramaMaskNode(d: DioramaCutUniforms) {
  const sampleNavAt = (xy: any) => {
    const navUv = xy.sub(d.uNavBoundsXY.xy).mul(d.uNavBoundsXY.zw);
    const inBounds = navUv.x.greaterThanEqual(0)
      .and(navUv.x.lessThanEqual(1))
      .and(navUv.y.greaterThanEqual(0))
      .and(navUv.y.lessThanEqual(1));
    const sampled = d.navMaskTex.sample(clamp(navUv, vec2(0), vec2(1)));
    return select(inBounds, vec4(sampled.r, sampled.g, sampled.b, sampled.a), vec4(0));
  };

  return Fn(() => {
    const keep = float(1).toVar();
    const pos = positionLocal;

    If(d.uRoofCut.greaterThan(0.5), () => {
      const sign = select(frontFacing, float(1), float(-1));
      const face = normalize(cross(dFdx(pos), dFdy(pos))).mul(sign);

      If(d.uHasNavMask.greaterThan(0.5), () => {
        // Trim far-outside skybox walls cleanly to the architectural diorama footprint.
        const outOfBox = pos.x.lessThan(d.uClipBoxXY.x)
          .or(pos.x.greaterThan(d.uClipBoxXY.z))
          .or(pos.y.lessThan(d.uClipBoxXY.y))
          .or(pos.y.greaterThan(d.uClipBoxXY.w));
        If(outOfBox, () => {
          keep.assign(0);
        }).Else(() => {
          const roofOffset = d.uRoofZ.sub(d.uDefaultRoofZ);
          const nav = sampleNavAt(pos.xy);

          If(nav.r.greaterThan(0.45), () => {
            const safeR = max(nav.r, float(0.001));
            const normLo = clamp(nav.g.div(safeR), float(0), float(1));
            const normHi = clamp(nav.b.div(safeR), float(0), float(1));
            const floorLo = d.uNavRangeZ.x.add(normLo.mul(d.uNavRangeZ.y));
            const floorHi = d.uNavRangeZ.x.add(normHi.mul(d.uNavRangeZ.y));
            const upperStory = pos.z.greaterThan(floorLo.add(135)).and(floorHi.greaterThan(floorLo.add(96)));
            const localFloor = select(upperStory, floorHi, floorLo);
            const cutZ = localFloor.add(124).add(roofOffset);

            // Slice horizontal ceilings and roofs cleanly over playable interiors;
            // keep vertical walls, arches, doorways, and non-playable building roofs intact.
            const cutCeiling = face.z.lessThan(-0.45).and(pos.z.greaterThan(localFloor.add(64)));
            const cutRoofTop = face.z.greaterThan(0.4).and(pos.z.greaterThan(cutZ));
            If(cutCeiling.or(cutRoofTop), () => {
              keep.assign(0);
            });
          }).ElseIf(nav.r.lessThan(0.25), () => {
            // Non-playable buildings keep their roofs intact; only slice camera-facing
            // upper exterior walls directly occluding a playable room behind them.
            const toCamXY = d.uCamSourcePos.xy.sub(pos.xy);
            const camDist = length(toCamXY);
            const viewDirXY = select(camDist.greaterThan(1), toCamXY.div(max(camDist, float(1))), vec2(0, 1));
            const behind = sampleNavAt(pos.xy.sub(viewDirXY.mul(34)));
            const isFrontWall = behind.r.greaterThan(0.72)
              .and(abs(face.z).lessThan(0.2))
              .and(dot(face.xy, viewDirXY).greaterThan(0.55));
            If(isFrontWall, () => {
              const safeR = max(behind.r, float(0.001));
              const bNormLo = clamp(behind.g.div(safeR), float(0), float(1));
              const bNormHi = clamp(behind.b.div(safeR), float(0), float(1));
              const bLo = d.uNavRangeZ.x.add(bNormLo.mul(d.uNavRangeZ.y));
              const bHi = d.uNavRangeZ.x.add(bNormHi.mul(d.uNavRangeZ.y));
              const bUpper = pos.z.greaterThan(bLo.add(135)).and(bHi.greaterThan(bLo.add(96)));
              const bFloor = select(bUpper, bHi, bLo);
              const bCutZ = bFloor.add(140).add(roofOffset);
              If(d.uCamSourcePos.z.greaterThan(bFloor.add(110)).and(pos.z.greaterThan(bCutZ)), () => {
                keep.assign(0);
              });
            });
          });
        });
      }).Else(() => {
        const legacyCut = face.z.lessThan(-0.55)
          .or(face.z.greaterThan(0.55).and(pos.z.greaterThan(d.uRoofZ.add(76))))
          .or(pos.z.greaterThan(d.uWallCapZ));
        If(legacyCut, () => {
          keep.assign(0);
        });
      });
    });

    return keep.greaterThan(0.5);
  })();
}
