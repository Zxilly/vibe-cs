import {
  Color, DataTexture, LinearFilter, RGBAFormat, Texture, Vector2, Vector3, Vector4,
} from 'three/webgpu';
import {
  Fn, If, clamp, cross, dFdx, dFdy, dot, float, frontFacing, max, min,
  normalize, positionLocal, renderGroup, select, texture, uniform, vec2,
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
    uRoofCut: uniform(0).setGroup(renderGroup),
    uFloorMinZ: uniform(-200).setGroup(renderGroup),
    uBackfaceBase: uniform(new Color(0x16171a)).setGroup(renderGroup),
    uNavBoundsXY: uniform(new Vector4(0, 0, 1, 1)).setGroup(renderGroup),
    uNavRangeZ: uniform(new Vector2(0, 1)).setGroup(renderGroup),
    uClipBoxXY: uniform(new Vector4(-1e6, -1e6, 1e6, 1e6)).setGroup(renderGroup),
    uCamSourcePos: uniform(new Vector3(0, 0, 1000)).setGroup(renderGroup),
    uFloorRange: uniform(new Vector2(-1e6, 1e6)).setGroup(renderGroup),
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

    // In a broadcast view skip the entire nav lookup. A missing mask has
    // zero coverage so it can never punch holes in an unclassified building.
    If(d.uRoofCut.greaterThan(0.5).or(d.uRevealLower.greaterThan(0.5)), () => {
      const uv = pos.xy.sub(d.uNavBoundsXY.xy).mul(d.uNavBoundsXY.zw);
      const nav = d.navMaskTex.sample(clamp(uv, vec2(0), vec2(1)));
      nav.updateMatrix = false;
      const covered = nav.r.greaterThan(0.85)
        .and(uv.x.greaterThanEqual(0)).and(uv.x.lessThanEqual(1))
        .and(uv.y.greaterThanEqual(0)).and(uv.y.lessThanEqual(1));
      const sign = select(frontFacing, float(1), float(-1));
      const face = normalize(cross(dFdx(pos), dFdy(pos))).mul(sign);
      If(covered, () => {
        const heights = clamp(nav.gb.div(nav.r), vec2(0), vec2(1)).mul(d.uNavRangeZ.y).add(d.uNavRangeZ.x);
        const lo = heights.x, hi = heights.y;
        // Mirage's underpass is only 128 units below the upper path.
        const stacked = hi.greaterThan(lo.add(96));
        const floor = select(stacked.and(pos.z.greaterThanEqual(hi.sub(8))), hi, lo);
        const underpass = d.uRevealLower.greaterThan(0.5).and(stacked)
          .and(lo.greaterThanEqual(d.uFloorRange.x))
          .and(pos.z.greaterThan(min(lo.add(112), hi.sub(16))));
        const ceiling = face.z.lessThan(-0.45).and(pos.z.greaterThan(floor.add(64)));
        const roof = face.z.greaterThan(0.4).and(pos.z.greaterThan(floor.add(124)));
        const cut = d.uRoofCut.greaterThan(0.5).and(ceiling.or(roof).or(pos.z.greaterThan(floor.add(180))));
        If(underpass.or(cut), () => { keep.assign(false); });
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
