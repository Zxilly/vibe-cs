import {
  DataTexture, LinearFilter, RGBAFormat, Texture, Vector2, Vector3, Vector4,
} from 'three/webgpu';
import {
  Fn, If, clamp, dot, float, max, min,
  positionLocal, renderGroup, select, texture, uniform, vec2,
} from 'three/tsl';
import { cutSourceUnits, DEFAULT_CUT_HEIGHT } from '../cutHeight.ts';

export const UNBOUNDED_Z = 1e6;

export const FALLBACK_NAV_MASK = (() => {
  const tex = new DataTexture(new Uint8Array([0, 0, 0, 0]), 1, 1, RGBAFormat);
  tex.minFilter = tex.magFilter = LinearFilter;
  tex.flipY = false;
  tex.needsUpdate = true;
  return tex;
})();

export function createDioramaCutUniforms() {
  const navMaskTex = texture(FALLBACK_NAV_MASK);
  return {
    uRoofCut: uniform(0).setGroup(renderGroup),
    uCutHeight: uniform(cutSourceUnits(DEFAULT_CUT_HEIGHT)).setGroup(renderGroup),
    uNavBoundsXY: uniform(new Vector4(0, 0, 1, 1)).setGroup(renderGroup),
    uNavRangeZ: uniform(new Vector2(UNBOUNDED_Z, 1)).setGroup(renderGroup),
    uFloorSplit: uniform(UNBOUNDED_Z).setGroup(renderGroup),
    uClipBoxXY: uniform(new Vector4(-1e6, -1e6, 1e6, 1e6)).setGroup(renderGroup),
    uCamSourcePos: uniform(new Vector3(0, 0, 1000)).setGroup(renderGroup),
    uFloorRange: uniform(new Vector2(-UNBOUNDED_Z, UNBOUNDED_Z)).setGroup(renderGroup),
    uRevealLower: uniform(0).setGroup(renderGroup),
    uFocus: uniform(new Vector4(0, 0, 0, 0)).setGroup(renderGroup),
    navMaskTex,
    setNavMask(tex: Texture) {
      navMaskTex.value = tex;
    },
  };
}

export type DioramaCutUniforms = ReturnType<typeof createDioramaCutUniforms>;

// Static visibility is shared by the main and cached sun-shadow passes.
// The table boundary must survive both closed roofs and a failed nav load.
export function createDioramaMaskNode(d: DioramaCutUniforms) {
  return Fn(() => {
    const pos = positionLocal;
    const box = d.uClipBoxXY;
    const inside = pos.x.greaterThanEqual(box.x).and(pos.x.lessThanEqual(box.z))
      .and(pos.y.greaterThanEqual(box.y)).and(pos.y.lessThanEqual(box.w))
      .and(pos.z.greaterThanEqual(d.uFloorRange.x)).and(pos.z.lessThan(d.uFloorRange.y));
    const keep = inside.toVar();

    // The fallback mask has no coverage and its height is unbounded.
    If(d.uRoofCut.greaterThan(0.5).or(d.uRevealLower.greaterThan(0.5)), () => {
      const uv = pos.xy.sub(d.uNavBoundsXY.xy).mul(d.uNavBoundsXY.zw);
      const nav = d.navMaskTex.sample(clamp(uv, vec2(0), vec2(1)));
      nav.updateMatrix = false;
      const covered = nav.r.greaterThan(0.85)
        .and(uv.x.greaterThanEqual(0)).and(uv.x.lessThanEqual(1))
        .and(uv.y.greaterThanEqual(0)).and(uv.y.lessThanEqual(1));
      // Leave 128 Source units of perimeter around walkable areas.
      If(nav.a.lessThan(128 / 255), () => {
        const heights = nav.gb.mul(d.uNavRangeZ.y).add(d.uNavRangeZ.x);
        const lo = heights.x, hi = heights.y;
        // Mirage's underpass is only 128 units below the upper path.
        const stacked = hi.greaterThan(lo.add(96));
        // A basement walkway can run under an upper-floor obstacle (Nuke
        // silos). Never use the basement's low ceiling to cut the room above.
        const upper = pos.z.greaterThanEqual(d.uFloorSplit).and(lo.lessThan(d.uFloorSplit));
        const local = select(stacked.and(pos.z.greaterThanEqual(hi.sub(8))), hi, lo);
        const floor = select(upper, max(hi, d.uFloorSplit), local);
        const underpass = d.uRevealLower.greaterThan(0.5).and(covered).and(stacked)
          .and(lo.greaterThanEqual(d.uFloorRange.x))
          .and(pos.z.greaterThan(min(lo.add(112), hi.sub(16))));
        // Open roofs and rafters within 28 units of walkable areas first.
        // At the default 5.9 m wall height leave 96 units of headroom here.
        const opening = nav.a.lessThan(28 / 255).and(pos.z.greaterThan(floor.add(max(96, d.uCutHeight.sub(136)))));
        const cut = d.uRoofCut.greaterThan(0.5).and(opening.or(pos.z.greaterThan(floor.add(d.uCutHeight))));
        If(underpass.or(cut), () => { keep.assign(false); });
      }).Else(() => {
        If(d.uRoofCut.greaterThan(0.5), () => {
          keep.assign(false);
        });
      });
    });
    return keep;
  })();
}

// Only the camera sees through the local aperture. Baking it into a static
// shadow would leave a patch of sunlight wherever the director first aimed.
export function createSightlineMask(d: DioramaCutUniforms) {
  return Fn(() => {
    const keep = float(1).toVar();
    const pos = positionLocal;
    If(d.uFocus.w.greaterThan(0).and(pos.z.greaterThan(d.uFocus.z.add(76))), () => {
      const ray = d.uCamSourcePos.sub(d.uFocus.xyz);
      const t = pos.z.sub(d.uFocus.z).div(max(ray.z, 1));
      const delta = pos.xy.sub(d.uFocus.xy.add(ray.xy.mul(t)));
      If(t.lessThan(1).and(dot(delta, delta).lessThan(d.uFocus.w)), () => { keep.assign(0); });
    });
    return keep.greaterThan(0.5);
  })();
}
