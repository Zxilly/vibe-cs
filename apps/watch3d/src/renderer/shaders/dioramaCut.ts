import {
  Color, DataTexture, LinearFilter, RGBAFormat, Texture, Vector2, Vector3, Vector4,
} from 'three/webgpu';
import {
  Fn, If, clamp, cross, dFdx, dFdy, dot, float, frontFacing, max, min,
  normalize, positionLocal, renderGroup, select, texture, uniform, vec2, vec4,
} from 'three/tsl';

export const FALLBACK_NAV_MASK = (() => {
  const tex = new DataTexture(new Uint8Array([0, 0, 0, 255]), 1, 1, RGBAFormat);
  tex.minFilter = tex.magFilter = LinearFilter;
  tex.flipY = false;
  tex.needsUpdate = true;
  return tex;
})();

export function createDioramaCutUniforms() {
  const navMaskTex = texture(FALLBACK_NAV_MASK);
  return {
    uRoofCut: uniform(1).setGroup(renderGroup),
    uRoofZ: uniform(260).setGroup(renderGroup),
    uDefaultRoofZ: uniform(260).setGroup(renderGroup),
    uWallCapZ: uniform(480).setGroup(renderGroup),
    uFloorMinZ: uniform(-200).setGroup(renderGroup),
    uBackfaceBase: uniform(new Color(0x16171a)).setGroup(renderGroup),
    uHasNavMask: uniform(0).setGroup(renderGroup),
    uNavBoundsXY: uniform(new Vector4(0, 0, 1, 1)).setGroup(renderGroup),
    uNavRangeZ: uniform(new Vector2(0, 1)).setGroup(renderGroup),
    uClipBoxXY: uniform(new Vector4(-1e6, -1e6, 1e6, 1e6)).setGroup(renderGroup),
    uCamSourcePos: uniform(new Vector3(0, 0, 1000)).setGroup(renderGroup),
    uFloorRange: uniform(new Vector2(-1e6, 1e6)).setGroup(renderGroup),
    uRevealLower: uniform(0).setGroup(renderGroup),
    uFocus: uniform(new Vector4()).setGroup(renderGroup),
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
    sampled.updateMatrix = false;
    return select(inBounds, vec4(sampled.r, sampled.g, sampled.b, sampled.a), vec4(0));
  };

  return Fn(() => {
    const keep = float(1).toVar();
    const pos = positionLocal;

    // Floor boundaries apply to walls, props and non-walkable areas too.
    If(pos.z.lessThan(d.uFloorRange.x).or(pos.z.greaterThanEqual(d.uFloorRange.y)), () => {
      keep.assign(0);
    });

    If(d.uRoofCut.greaterThan(0.5), () => {
      const sign = select(frontFacing, float(1), float(-1));
      const face = normalize(cross(dFdx(pos), dFdy(pos))).mul(sign);

      // Open a narrow sightline to the director's subject even under a
      // bridge on maps without global floors. Leave cover at body height.
      If(d.uFocus.w.greaterThan(0).and(pos.z.greaterThan(d.uFocus.z.add(76))), () => {
        const ray = d.uCamSourcePos.sub(d.uFocus.xyz);
        const t = pos.z.sub(d.uFocus.z).div(max(ray.z, 1));
        const delta = pos.xy.sub(d.uFocus.xy.add(ray.xy.mul(t)));
        If(t.lessThan(1).and(dot(delta, delta).lessThan(d.uFocus.w)), () => {
          keep.assign(0);
        });
      });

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

          If(nav.r.greaterThan(0.85), () => {
            const safeR = max(nav.r, float(0.001));
            const normLo = clamp(nav.g.div(safeR), float(0), float(1));
            const normHi = clamp(nav.b.div(safeR), float(0), float(1));
            const floorLo = d.uNavRangeZ.x.add(normLo.mul(d.uNavRangeZ.y));
            const floorHi = d.uNavRangeZ.x.add(normHi.mul(d.uNavRangeZ.y));
            // The lower tunnel on Mirage is only 128 units below the upper
            // walkable surface. Allow for the nav mesh's small vertical bias.
            const stacked = floorHi.greaterThan(floorLo.add(96));
            const upperStory = stacked.and(pos.z.greaterThanEqual(floorHi.sub(8)));
            const localFloor = select(upperStory, floorHi, floorLo);
            const cutZ = localFloor.add(124).add(roofOffset);
            const underpass = d.uRevealLower.greaterThan(0.5).and(stacked)
              .and(floorLo.greaterThanEqual(d.uFloorRange.x))
              .and(pos.z.greaterThan(min(floorLo.add(112), floorHi.sub(16))));

            // Only slice roofs/ceilings directly above walkable interior nav paths.
            // Solid/non-playable buildings and their roofs, parapets, and walls are never touched.
            const cutCeiling = face.z.lessThan(-0.45).and(pos.z.greaterThan(localFloor.add(64)));
            const cutRoofTop = face.z.greaterThan(0.4).and(pos.z.greaterThan(cutZ));
            If(underpass.or(cutCeiling).or(cutRoofTop).or(pos.z.greaterThan(cutZ.add(56))), () => {
              keep.assign(0);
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
